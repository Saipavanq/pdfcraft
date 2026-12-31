//! Retire shading data along with its painting operators.

use std::collections::HashSet;

use pdfcraft_cos::{DecodeBudget, Dict, Document, ObjRef, Object, reachable_objects, serialize};
use sha2::{Digest, Sha256};

use crate::{RedactError, interp, type3};

fn scan_limit() -> RedactError {
    RedactError::Refused("the shading data could not be checked for remaining references within the scan limits".into())
}

fn shared_shading() -> RedactError {
    RedactError::Refused("shading data removed under a redaction is still shared or reachable".into())
}

/// Unlink the named shadings from these resources, after checking for surviving consumers.
pub(super) fn retire(
    doc: &Document,
    budget: &mut DecodeBudget,
    res: &mut Dict,
    content: &[Vec<u8>],
    removed: &HashSet<Vec<u8>>,
    page: Option<&Dict>,
    inherited_glyph_resources: bool,
) -> Result<Vec<Object>, RedactError> {
    if removed.is_empty() {
        return Ok(Vec::new());
    }
    let Some(entry) = res.get(b"Shading") else { return Ok(Vec::new()) };
    let Some(mut shadings) = doc.resolve(entry).as_dict().cloned() else {
        return Err(RedactError::Refused("the removed shading's resource dictionary can't be read".into()));
    };
    if !removed.iter().any(|name| shadings.contains(name)) {
        return Ok(Vec::new());
    }
    let ops = interp::resource_ops(doc, budget, res, content)?;
    if ops.iter().any(|op| op.is("sh") && op.last_name().is_some_and(|n| removed.contains(n) && shadings.contains(n))) {
        return Err(shared_shading());
    }

    // These consumers can inherit the shading names without a visible sh in resource_ops.
    // Refuse when they may still need a removed entry rather than breaking their rendering.
    if inherited_glyph_resources
        || page.is_some_and(|p| !type3::resourceless_appearances(doc, p).is_empty())
        || res
            .get(b"Font")
            .and_then(|f| doc.resolve(f).as_dict().cloned())
            .is_some_and(|fonts| fonts.iter().any(|(_, f)| doc.resolve(f).as_dict().is_some_and(|d| interp::type3_without_resources(doc, d))))
        || may_inherit_from_graphics_state(doc, res, &ops)
    {
        return Err(shared_shading());
    }

    let retired = removed.iter().filter_map(|name| shadings.remove(name)).collect();
    if shadings.is_empty() {
        res.remove(b"Shading");
    } else {
        res.set(b"Shading".to_vec(), Object::Dict(shadings));
    }
    Ok(retired)
}

fn may_inherit_from_graphics_state(doc: &Document, res: &Dict, ops: &[pdfcraft_content::Op]) -> bool {
    let Some(states) = res.get(b"ExtGState").map(|states| doc.resolve(states)) else { return false };
    let Some(states) = states.as_dict() else { return false };
    ops.iter().filter(|op| op.is("gs")).filter_map(|op| op.last_name().and_then(|name| states.get(name))).any(|state| {
        let state = doc.resolve(state);
        let Some(state) = state.as_dict() else { return false };
        state.contains(b"Font")
            || state.get(b"SMask").and_then(|mask| doc.resolve(mask).as_dict().and_then(|mask| mask.get(b"G").cloned())).is_some_and(|group| {
                doc.resolve(&group).as_dict().is_some_and(|group| group.get(b"Resources").is_none_or(|r| doc.resolve(r).as_dict().is_none()))
            })
    })
}

fn children(object: &Object) -> impl Iterator<Item = &Object> {
    let dict = match object {
        Object::Dict(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    };
    let array = match object {
        Object::Array(a) => Some(a),
        _ => None,
    };
    dict.into_iter().flat_map(|d| d.iter().map(|(_, value)| value)).chain(array.into_iter().flatten())
}

/// A full save only drops unreachable objects. Follow shading data through indirect references
/// (including sampled functions), and look for direct definitions in shared resource holders.
pub(super) fn check_unreachable(doc: &Document, retired: &[Object]) -> Result<(), RedactError> {
    if retired.is_empty() {
        return Ok(());
    }
    let reachable = reachable_objects(doc)?;
    let mut work = 2_000_000usize;
    let mut seen = HashSet::<ObjRef>::new();
    fn check_refs(
        doc: &Document,
        object: &Object,
        reachable: &HashSet<u32>,
        seen: &mut HashSet<ObjRef>,
        work: &mut usize,
        depth: usize,
    ) -> Result<(), RedactError> {
        *work = work.checked_sub(1).filter(|_| depth < 128).ok_or_else(scan_limit)?;
        if let Object::Ref(r) = object {
            if seen.insert(*r) {
                if reachable.contains(&r.num) {
                    return Err(shared_shading());
                }
                check_refs(doc, &doc.get(*r), reachable, seen, work, depth + 1)?;
            }
        } else {
            for child in children(object) {
                check_refs(doc, child, reachable, seen, work, depth + 1)?;
            }
        }
        Ok(())
    }
    for object in retired {
        check_refs(doc, object, &reachable, &mut seen, &mut work, 0)?;
    }

    fn fingerprint(object: &Object, work: &mut usize) -> Result<[u8; 32], RedactError> {
        let mut encoded = Vec::new();
        serialize(object, &mut encoded);
        *work = work.checked_sub(1 + encoded.len() / 64).ok_or_else(scan_limit)?;
        Ok(Sha256::digest(encoded).into())
    }
    let direct = retired.iter().filter(|o| matches!(o, Object::Dict(_))).map(|o| fingerprint(o, &mut work)).collect::<Result<HashSet<_>, _>>()?;
    if direct.is_empty() {
        return Ok(());
    }
    fn check_direct(object: &Object, direct: &HashSet<[u8; 32]>, work: &mut usize, depth: usize) -> Result<(), RedactError> {
        *work = work.checked_sub(1).filter(|_| depth < 128).ok_or_else(scan_limit)?;
        if matches!(object, Object::Dict(d) if d.contains(b"ShadingType")) && direct.contains(&fingerprint(object, work)?) {
            return Err(shared_shading());
        }
        for child in children(object) {
            check_direct(child, direct, work, depth + 1)?;
        }
        Ok(())
    }
    for (_, value) in doc.trailer().iter() {
        check_direct(value, &direct, &mut work, 0)?;
    }
    for (_, object) in doc.scan_objects_subset(reachable.into_iter().collect()) {
        let object = object?;
        check_direct(&object, &direct, &mut work, 0)?;
    }
    Ok(())
}
