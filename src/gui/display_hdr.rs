//! OS-level HDR display status detection (especially Windows 10/11 where DX12
//! may expose `Rgba16Float` swapchains even while Windows HDR is turned off).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayHdrStatus {
    /// OS HDR is active and the wgpu swapchain uses `Rgba16Float`.
    Active,
    /// Windows HDR is turned off in Display Settings (output is clipped to SDR).
    OsHdrDisabled,
    /// GPU surface fell back to 8-bit SDR (`Bgra8UnormSrgb` / `Rgba8UnormSrgb`).
    SurfaceSdrFallback,
}

impl DisplayHdrStatus {
    pub fn detect(is_hdr_surface: bool) -> Self {
        if !is_hdr_surface {
            return DisplayHdrStatus::SurfaceSdrFallback;
        }
        #[cfg(target_os = "windows")]
        {
            match windows_any_display_hdr_enabled() {
                Some(true) => DisplayHdrStatus::Active,
                Some(false) => DisplayHdrStatus::OsHdrDisabled,
                None => DisplayHdrStatus::Active,
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            DisplayHdrStatus::Active
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn windows_any_display_hdr_enabled() -> Option<bool> {
    // Win32 DisplayConfig structs (standard stable ABI in user32.dll since Windows 7/10).
    const QDC_ONLY_ACTIVE_PATHS: u32 = 0x0000_0002;
    const DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO: i32 = 9;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Luid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct PathSourceInfo {
        adapter_id: Luid,
        id: u32,
        mode_info_idx: u32,
        status_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rational {
        numerator: u32,
        denominator: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct PathTargetInfo {
        adapter_id: Luid,
        id: u32,
        mode_info_idx: u32,
        output_technology: u32,
        rotation: u32,
        scaling: u32,
        refresh_rate: Rational,
        scanline_ordering: u32,
        target_available: i32,
        status_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct PathInfo {
        source_info: PathSourceInfo,
        target_info: PathTargetInfo,
        flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ModeInfo {
        raw: [u8; 64],
    }
    impl Default for ModeInfo {
        fn default() -> Self {
            Self { raw: [0; 64] }
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct DeviceInfoHeader {
        info_type: i32,
        size: u32,
        adapter_id: Luid,
        id: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct AdvancedColorInfo {
        header: DeviceInfoHeader,
        // Bit 0: advancedColorSupported, Bit 1: advancedColorEnabled
        value: u32,
        color_encoding: u32,
        bits_per_color_channel: u32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetDisplayConfigBufferSizes(
            flags: u32,
            num_path_array_elements: *mut u32,
            num_mode_info_array_elements: *mut u32,
        ) -> i32;
        fn QueryDisplayConfig(
            flags: u32,
            num_path_array_elements: *mut u32,
            path_array: *mut PathInfo,
            num_mode_info_array_elements: *mut u32,
            mode_info_array: *mut ModeInfo,
            current_topology_id: *mut u32,
        ) -> i32;
        fn DisplayConfigGetDeviceInfo(request_packet: *mut DeviceInfoHeader) -> i32;
    }

    unsafe {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) != 0
            || path_count == 0
        {
            return None;
        }
        let mut paths = vec![PathInfo::default(); path_count as usize];
        let mut modes = vec![ModeInfo::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            std::ptr::null_mut(),
        ) != 0
        {
            return None;
        }

        let mut queried_any = false;
        for p in &paths[..path_count as usize] {
            let mut info = AdvancedColorInfo {
                header: DeviceInfoHeader {
                    info_type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                    size: std::mem::size_of::<AdvancedColorInfo>() as u32,
                    adapter_id: p.target_info.adapter_id,
                    id: p.target_info.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut info.header as *mut DeviceInfoHeader) == 0 {
                queried_any = true;
                // Bit 1 = advancedColorEnabled (Windows HDR switch ON)
                if (info.value & 0x02) != 0 {
                    return Some(true);
                }
            }
        }
        if queried_any {
            Some(false)
        } else {
            None
        }
    }
}
