//! Windows desktop blur for the main window. The renderer supplies premultiplied surface alpha.

use std::sync::Arc;
use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use winsafe::{DwmAttr, HWND, MARGINS, co};

/// Desktop Acrylic via DWMWA_SYSTEMBACKDROP_TYPE starts at Windows 11 build 22621.
pub(super) fn supported() -> bool {
    // Composition is always on at this version. DwmIsCompositionEnabled can still
    // report false for manifests without a Windows 8 compatibility entry.
    super::compatibility_frame::windows_build().is_some_and(|build| build >= 22621)
}

/// A DirectComposition visual accepts alpha. The DX12 HWND swap chain only accepts opaque pixels.
pub(super) fn has_composition_surface(options: &eframe::NativeOptions) -> bool {
    use eframe::{egui_wgpu::WgpuSetup, wgpu};
    supported()
        && matches!(&options.wgpu_options.wgpu_setup, WgpuSetup::CreateNew(setup)
            if setup.instance_descriptor.backends.contains(wgpu::Backends::DX12)
                && setup.instance_descriptor.backend_options.dx12.presentation_system == wgpu::Dx12SwapchainKind::DxgiFromVisual)
}

/// Drive the material on the UI thread and report DWM failures to the renderer so it stays solid.
/// Look up the live HWND the same way as the borderless guard to keep the Win32 calls safe.
pub(super) fn controller(window: &Arc<winit::window::Window>) -> Option<impl FnMut(bool) -> bool + 'static> {
    let RawWindowHandle::Win32(raw) = window.window_handle().ok()?.as_raw() else { return None };
    let target = raw.hwnd.get();
    let window = Arc::downgrade(window);
    let mut previous = (false, true);
    Some(move |enable| {
        if previous.0 != enable {
            let mut applied = false;
            if let Some(_live_window) = window.upgrade() {
                let _ = winsafe::EnumThreadWindows(winsafe::GetCurrentThreadId(), |hwnd| {
                    if hwnd.ptr() as isize == target {
                        applied = apply(&hwnd, enable);
                    }
                    true
                });
            }
            previous = (enable, applied);
        }
        previous.1
    })
}

fn apply(hwnd: &HWND, enable: bool) -> bool {
    let set = |material| hwnd.DwmSetWindowAttribute(DwmAttr::SystemBackdropType(material));
    let margins = |width| MARGINS { cxLeftWidth: width, cxRightWidth: width, cyTopHeight: width, cyBottomHeight: width };
    // Extend the system backdrop behind the full DirectComposition visual, including the client area.
    let result = if enable {
        hwnd.DwmExtendFrameIntoClientArea(&margins(-1)).and_then(|()| set(co::DWMSBT::TRANSIENTWINDOW))
    } else {
        set(co::DWMSBT::AUTO).and(hwnd.DwmExtendFrameIntoClientArea(&margins(0)))
    };
    if let Err(error) = result {
        let _ = set(co::DWMSBT::AUTO);
        let _ = hwnd.DwmExtendFrameIntoClientArea(&margins(0));
        log::warn!("Windows could not change the window backdrop: {error}");
        return false;
    }
    true
}
