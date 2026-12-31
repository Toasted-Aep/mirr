// Windows audio output device enumeration and default device change monitoring

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use tauri::{AppHandle, Emitter};

/// Per-app volume stored in fixed-point hundredths of a percent (`0..=10000`). It starts
/// at full, so that what is heard is as loud as the phone's volume says.
/// Controls ONLY Mirr's own audio output (AirPlay 2 `WasapiSink` gain + `uxplay.exe` per-session
/// `ISimpleAudioVolume`), never Windows system master volume.
static APP_VOLUME_PCT_X100: AtomicU32 = AtomicU32::new(10000);
/// Local pause state for AirPlay 2 playback when toggled from the Mirr UI.
static APP_PAUSED: AtomicBool = AtomicBool::new(false);
/// How many skips over several songs are under way; Mirr is silent meanwhile.
static HUSHED: AtomicU32 = AtomicU32::new(0);

pub fn app_volume_pct() -> f32 {
    (APP_VOLUME_PCT_X100.load(Ordering::Relaxed) as f32) / 100.0
}

pub fn set_app_volume_pct_state(pct: f32) -> f32 {
    let clamped = if pct.is_finite() {
        pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    APP_VOLUME_PCT_X100.store((clamped * 100.0).round() as u32, Ordering::Relaxed);
    clamped
}

/// Linear amplitude gain (`0.0..=1.0`) applied to Mirr's `WasapiSink` PCM output.
/// Uses a smooth quadratic perceptual taper (`(pct/100)^2`) and returns `0.0` while paused or hushed.
pub fn app_volume_gain() -> f32 {
    if APP_PAUSED.load(Ordering::Relaxed) || HUSHED.load(Ordering::Relaxed) > 0 {
        return 0.0;
    }
    let lin = (app_volume_pct() / 100.0).clamp(0.0, 1.0);
    lin * lin
}

/// Silence that lasts as long as this value lives, whatever ends it.
pub struct Hush(());

pub fn hush() -> Hush {
    HUSHED.fetch_add(1, Ordering::Relaxed);
    Hush(())
}

impl Drop for Hush {
    fn drop(&mut self) {
        HUSHED.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn is_app_paused() -> bool {
    APP_PAUSED.load(Ordering::Relaxed)
}

pub fn set_app_paused(paused: bool) {
    APP_PAUSED.store(paused, Ordering::Relaxed);
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SpatialCapabilities {
    pub is_spatial_supported: bool,
    pub is_dolby_atmos: bool,
    pub spatial_technology: String,
    pub active_format: String,
    pub max_channels: u32,
}

impl Default for SpatialCapabilities {
    fn default() -> Self {
        Self {
            is_spatial_supported: false,
            is_dolby_atmos: false,
            spatial_technology: "None".to_string(),
            active_format: String::new(),
            max_channels: 2,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    #[serde(default)]
    pub supports_spatial: bool,
    #[serde(default)]
    pub is_dolby_atmos: bool,
    #[serde(default)]
    pub spatial_technology: String,
}

#[cfg(windows)]
mod win_audio {
    use super::{AudioDevice, SpatialCapabilities};
    use windows::core::{PCWSTR, PWSTR, Result, GUID};
    use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE, S_OK, S_FALSE};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PROPVARIANT};
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

    #[repr(C)]
    pub struct ISpatialAudioClient_Vtbl {
        pub base__: windows::core::IUnknown_Vtbl,
        pub get_static_object_position_mask: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> windows::core::HRESULT,
        pub get_native_static_object_type_mask: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> windows::core::HRESULT,
        pub get_max_dynamic_object_count: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> windows::core::HRESULT,
        pub get_supported_audio_object_format_enumerator: unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> windows::core::HRESULT,
        pub get_max_frame_count: unsafe extern "system" fn(*mut core::ffi::c_void, *const core::ffi::c_void, *mut u32) -> windows::core::HRESULT,
        pub is_audio_object_format_supported: unsafe extern "system" fn(*mut core::ffi::c_void, *const core::ffi::c_void) -> windows::core::HRESULT,
        pub is_spatial_audio_stream_available: unsafe extern "system" fn(*mut core::ffi::c_void, *const windows::core::GUID, *const core::ffi::c_void) -> windows::core::HRESULT,
        pub activate_spatial_audio_stream: unsafe extern "system" fn(*mut core::ffi::c_void, *const core::ffi::c_void, *const windows::core::GUID, *mut *mut core::ffi::c_void) -> windows::core::HRESULT,
    }

    #[repr(transparent)]
    #[derive(Clone, PartialEq, Eq)]
    pub struct ISpatialAudioClient(pub windows::core::IUnknown);

    unsafe impl windows::core::Interface for ISpatialAudioClient {
        type Vtable = ISpatialAudioClient_Vtbl;
        const IID: windows::core::GUID = windows::core::GUID::from_u128(0xbbf8e066_aaaa_49be_9a4d_fd2a858ea27f);
    }

    // PKEY_Device_FriendlyName: {a45c254e-df1c-4efd-8020-67d146a850e0}, 14
    pub const PKEY_DEVICE_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    // PKEY_Device_DeviceDesc: {a45c254e-df1c-4efd-8020-67d146a850e0}, 2
    pub const PKEY_DEVICE_DEVICE_DESC: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 2,
    };

    fn propvariant_to_string(pv: &PROPVARIANT) -> Option<String> {
        unsafe {
            // Check if VT_LPWSTR (31)
            let vt = pv.Anonymous.Anonymous.vt;
            if vt.0 == 31 {
                let pwsz = pv.Anonymous.Anonymous.Anonymous.pwszVal;
                if !pwsz.is_null() {
                    return pwsz.to_string().ok();
                }
            }
        }
        None
    }

    /// RAII guard wrapping a COM PROPVARIANT.
    /// Calls `PropVariantClear` on drop, preventing heap leaks.
    pub struct PropVariantGuard(pub PROPVARIANT);

    impl PropVariantGuard {
        pub fn new() -> Self {
            Self(PROPVARIANT::default())
        }

        pub fn to_string(&self) -> Option<String> {
            propvariant_to_string(&self.0)
        }
    }

    impl Drop for PropVariantGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = PropVariantClear(&mut self.0);
            }
        }
    }

    impl std::ops::Deref for PropVariantGuard {
        type Target = PROPVARIANT;
        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl std::ops::DerefMut for PropVariantGuard {
        fn deref_mut(&mut self) -> &mut Self::Target {
            &mut self.0
        }
    }

    /// RAII guard for COM initialization.
    /// Balances `CoInitializeEx` with `CoUninitialize` when returning `S_OK` or `S_FALSE`.
    /// Does NOT uninitialize when `RPC_E_CHANGED_MODE` is returned.
    pub struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        pub fn new() -> Self {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                let should_uninit = (hr == S_OK || hr == S_FALSE) && hr != RPC_E_CHANGED_MODE;
                Self { should_uninit }
            }
        }

        pub fn should_uninitialize(&self) -> bool {
            self.should_uninit
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    fn get_device_name(dev: &IMMDevice) -> Option<String> {
        unsafe {
            let store: IPropertyStore = dev.OpenPropertyStore(STGM_READ).ok()?;
            if let Ok(pv) = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).map(PropVariantGuard) {
                if let Some(s) = pv.to_string() {
                    if !s.trim().is_empty() {
                        return Some(s);
                    }
                }
            }
            if let Ok(pv) = store.GetValue(&PKEY_DEVICE_DEVICE_DESC).map(PropVariantGuard) {
                if let Some(s) = pv.to_string() {
                    if !s.trim().is_empty() {
                        return Some(s);
                    }
                }
            }
        }
        None
    }

    fn check_registry_for_dolby(guid_str: &str) -> (bool, String) {
        let clean_guid = if let Some(idx) = guid_str.rfind('{') {
            &guid_str[idx..]
        } else {
            guid_str
        };

        let subkeys = [
            format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{clean_guid}\FxProperties"),
            format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{clean_guid}\Properties"),
        ];

        for subkey in &subkeys {
            let wide: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
            let mut hkey: HKEY = HKEY::default();
            let res = unsafe {
                RegOpenKeyExW(
                    HKEY_LOCAL_MACHINE,
                    PCWSTR::from_raw(wide.as_ptr()),
                    None,
                    KEY_READ,
                    &mut hkey,
                )
            };
            if res.is_ok() && !hkey.is_invalid() {
                let mut index = 0u32;
                let mut val_name = [0u16; 512];
                let mut data = [0u8; 2048];

                loop {
                    let mut val_name_len = val_name.len() as u32;
                    let mut data_len = data.len() as u32;
                    let mut val_type = 0u32;

                    let enum_res = unsafe {
                        RegEnumValueW(
                            hkey,
                            index,
                            Some(PWSTR::from_raw(val_name.as_mut_ptr())),
                            &mut val_name_len,
                            None,
                            Some(&mut val_type),
                            Some(data.as_mut_ptr()),
                            Some(&mut data_len),
                        )
                    };

                    if enum_res.is_err() {
                        break;
                    }

                    if (val_type == 1 || val_type == 2 || val_type == 7) && data_len >= 2 {
                        let u16_slice = unsafe {
                            std::slice::from_raw_parts(
                                data.as_ptr() as *const u16,
                                (data_len as usize) / 2,
                            )
                        };
                        let text = String::from_utf16_lossy(u16_slice);
                        let upper = text.to_uppercase();
                        if upper.contains("DOLBY")
                            || upper.contains("ATMOS")
                            || upper.contains("DAX3")
                            || upper.contains("0EBD8605")
                            || upper.contains("25C1BC6B")
                            || upper.contains("4C81E564")
                            || upper.contains("1459AC38")
                            || upper.contains("A289735D")
                        {
                            unsafe { let _ = RegCloseKey(hkey); }
                            return (true, "Dolby Atmos (Hardware / DAX3)".to_string());
                        }
                    }
                    index += 1;
                }
                unsafe { let _ = RegCloseKey(hkey); }
            }
        }
        (false, String::new())
    }

    pub fn get_device_spatial_capabilities(dev: &IMMDevice, id_str: &str, name: &str) -> SpatialCapabilities {
        let mut caps = SpatialCapabilities::default();

        // 1. Check ISpatialAudioClient COM activation
        unsafe {
            let spatial_res: Result<ISpatialAudioClient> = dev.Activate(CLSCTX_ALL, None);
            if spatial_res.is_ok() {
                caps.is_spatial_supported = true;
                caps.spatial_technology = "Windows Spatial Audio".to_string();
            }
        }

        // 2. Query channel count from WASAPI mix format
        unsafe {
            if let Ok(client) = dev.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                if let Ok(p_format) = client.GetMixFormat() {
                    if !p_format.is_null() {
                        caps.max_channels = (*p_format).nChannels as u32;
                        CoTaskMemFree(Some(p_format as *const _));
                    }
                }
            }
        }

        // 3. Check registry for Dolby Atmos APOs and services
        let (has_reg_dolby, reg_tech) = check_registry_for_dolby(id_str);
        if has_reg_dolby {
            caps.is_dolby_atmos = true;
            caps.is_spatial_supported = true;
            caps.spatial_technology = if !reg_tech.is_empty() {
                reg_tech
            } else {
                "Dolby Atmos".to_string()
            };
        }

        // 4. Check device friendly name for Dolby / Atmos keywords
        let lower_name = name.to_lowercase();
        if lower_name.contains("dolby") || lower_name.contains("atmos") {
            caps.is_dolby_atmos = true;
            caps.is_spatial_supported = true;
            caps.spatial_technology = "Dolby Atmos".to_string();
        }

        // 5. Check property store for Dolby strings
        unsafe {
            if let Ok(store) = dev.OpenPropertyStore(STGM_READ) {
                if let Ok(count) = store.GetCount() {
                    for i in 0..count {
                        let mut key = PROPERTYKEY::default();
                        if store.GetAt(i, &mut key).is_ok() {
                            if let Ok(val) = store.GetValue(&key).map(PropVariantGuard) {
                                if let Some(s) = val.to_string() {
                                    let s_lower = s.to_lowercase();
                                    if s_lower.contains("dolby") || s_lower.contains("atmos") {
                                        caps.is_dolby_atmos = true;
                                        caps.is_spatial_supported = true;
                                        caps.spatial_technology = "Dolby Atmos".to_string();
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        caps
    }

    pub fn get_spatial_capabilities(device_id: Option<&str>) -> SpatialCapabilities {
        unsafe {
            let _com = ComGuard::new();
            let enumerator: Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL);
            let Ok(enumerator) = enumerator else {
                return SpatialCapabilities::default();
            };

            let dev_res: Result<IMMDevice> = if let Some(id) = device_id {
                if id == "default" || id.is_empty() {
                    enumerator.GetDefaultAudioEndpoint(eRender, eConsole)
                } else if id.starts_with('{') {
                    use windows::core::HSTRING;
                    enumerator
                        .GetDevice(&HSTRING::from(id))
                        .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
                } else {
                    // Match by friendly name or substring
                    let mut matched = None;
                    if let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
                        if let Ok(count) = collection.GetCount() {
                            for i in 0..count {
                                if let Ok(d) = collection.Item(i) {
                                    let dev_name = get_device_name(&d).unwrap_or_default();
                                    if dev_name.eq_ignore_ascii_case(id)
                                        || dev_name.to_lowercase().contains(&id.to_lowercase())
                                        || id.to_lowercase().contains(&dev_name.to_lowercase())
                                    {
                                        matched = Some(d);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    match matched {
                        Some(d) => Ok(d),
                        None => enumerator.GetDefaultAudioEndpoint(eRender, eConsole),
                    }
                }
            } else {
                enumerator.GetDefaultAudioEndpoint(eRender, eConsole)
            };

            let Ok(dev) = dev_res else {
                return SpatialCapabilities::default();
            };

            let id_str = dev.GetId().ok().map(|s| s.to_string().unwrap_or_default()).unwrap_or_default();
            let name = get_device_name(&dev).unwrap_or_default();
            get_device_spatial_capabilities(&dev, &id_str, &name)
        }
    }

    /// The Windows volume of one output, the one its speaker icon shows. Never
    /// falls back to another output: turning up the wrong one is worse than none.
    unsafe fn endpoint_volume(device_id: &str) -> Result<IAudioEndpointVolume> {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        enumerator.GetDevice(&windows::core::HSTRING::from(device_id))?.Activate(CLSCTX_ALL, None)
    }

    pub fn windows_volume(device_id: &str) -> Result<f32> {
        unsafe {
            let _com = ComGuard::new();
            Ok(endpoint_volume(device_id)?.GetMasterVolumeLevelScalar()? * 100.0)
        }
    }

    pub fn set_windows_volume(pct: f32, unmute: bool, device_id: &str) -> Result<()> {
        unsafe {
            let _com = ComGuard::new();
            let volume = endpoint_volume(device_id)?;
            volume.SetMasterVolumeLevelScalar((pct / 100.0).clamp(0.0, 1.0), std::ptr::null())?;
            if unmute && volume.GetMute()?.as_bool() {
                volume.SetMute(false, std::ptr::null())?;
            }
            Ok(())
        }
    }

    pub fn list_devices() -> Vec<AudioDevice> {
        let mut result = Vec::new();
        unsafe {
            let _com = ComGuard::new();
            let enumerator: Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL);
            let Ok(enumerator) = enumerator else {
                return result;
            };

            let default_id: Option<String> = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .ok()
                .and_then(|dev| dev.GetId().ok())
                .map(|id| id.to_string().unwrap_or_default());

            if let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
                if let Ok(count) = collection.GetCount() {
                    for i in 0..count {
                        if let Ok(dev) = collection.Item(i) {
                            if let Ok(id_pwstr) = dev.GetId() {
                                let id_str = id_pwstr.to_string().unwrap_or_default();
                                let is_def = default_id.as_deref() == Some(&id_str);
                                let name = get_device_name(&dev).unwrap_or_else(|| {
                                    format!("Audio Device {}", i + 1)
                                });
                                let caps = get_device_spatial_capabilities(&dev, &id_str, &name);
                                result.push(AudioDevice {
                                    id: id_str,
                                    name,
                                    is_default: is_def,
                                    supports_spatial: caps.is_spatial_supported,
                                    is_dolby_atmos: caps.is_dolby_atmos,
                                    spatial_technology: caps.spatial_technology,
                                });
                            }
                        }
                    }
                }
            }
        }
        result
    }

    pub fn get_default_device() -> Option<AudioDevice> {
        unsafe {
            let _com = ComGuard::new();
            let enumerator: Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL);
            let enumerator = enumerator.ok()?;
            let dev = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let id = dev.GetId().ok()?.to_string().unwrap_or_default();
            let name = get_device_name(&dev).unwrap_or_else(|| "Default Audio Device".to_string());
            let caps = get_device_spatial_capabilities(&dev, &id, &name);
            Some(AudioDevice {
                id,
                name,
                is_default: true,
                supports_spatial: caps.is_spatial_supported,
                is_dolby_atmos: caps.is_dolby_atmos,
                spatial_technology: caps.spatial_technology,
            })
        }
    }

    pub fn get_volume(_device_id: Option<&str>) -> Result<f32> {
        // Balance COM apartment initialization on the caller thread for contract parity,
        // while returning Mirr's per-app volume without touching Windows system volume.
        let _com = ComGuard::new();
        Ok(super::app_volume_pct())
    }

    pub fn set_volume(pct: f32, device_id: Option<&str>) -> Result<()> {
        let clamped_pct = super::set_app_volume_pct_state(pct);
        let scalar = (clamped_pct / 100.0).clamp(0.0, 1.0);

        unsafe {
            let _com = ComGuard::new();
            // Only apply Windows per-process WASAPI session volume to the UxPlay sidecar PID
            // (AirPlay 1). AirPlay 2 (`mirr.exe`) scales its own PCM directly in `WasapiSink`
            // so we never double-attenuate `mirr.exe` and NEVER modify system master volume.
            let uxplay_pid = crate::embed::engine_pid();
            if uxplay_pid == 0 {
                return Ok(());
            }

            let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
                return Ok(());
            };
            let dev_res: Result<IMMDevice> = if let Some(id) = device_id {
                if id == "default" || id.is_empty() {
                    enumerator.GetDefaultAudioEndpoint(eRender, eConsole)
                } else {
                    use windows::core::HSTRING;
                    enumerator
                        .GetDevice(&HSTRING::from(id))
                        .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
                }
            } else {
                enumerator.GetDefaultAudioEndpoint(eRender, eConsole)
            };
            let Ok(dev) = dev_res else {
                return Ok(());
            };

            let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                return Ok(());
            };
            let Ok(session_enum) = mgr.GetSessionEnumerator() else {
                return Ok(());
            };
            let Ok(count) = session_enum.GetCount() else {
                return Ok(());
            };
            for i in 0..count {
                if let Ok(ctrl) = session_enum.GetSession(i) {
                    if let Ok(ctrl2) = windows::core::Interface::cast::<IAudioSessionControl2>(&ctrl) {
                        if let Ok(pid) = ctrl2.GetProcessId() {
                            if pid == uxplay_pid {
                                if let Ok(simple_vol) = windows::core::Interface::cast::<ISimpleAudioVolume>(&ctrl) {
                                    let _ = simple_vol.SetMasterVolume(scalar, std::ptr::null());
                                    let _ = simple_vol.SetMute(scalar <= 0.0, std::ptr::null());
                                }
                            }
                        }
                    }
                }
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
pub use win_audio::{ComGuard, PropVariantGuard};

#[cfg(not(windows))]
pub struct PropVariantGuard;

#[cfg(not(windows))]
impl PropVariantGuard {
    pub fn new() -> Self { Self }
    pub fn to_string(&self) -> Option<String> { None }
}

#[cfg(not(windows))]
pub struct ComGuard;

#[cfg(not(windows))]
impl ComGuard {
    pub fn new() -> Self { Self }
    pub fn should_uninitialize(&self) -> bool { false }
}

pub fn get_volume(device_id: Option<&str>) -> Result<f32, String> {
    #[cfg(windows)]
    return win_audio::get_volume(device_id).map_err(|e| e.to_string());
    #[cfg(not(windows))]
    {
        let _ = device_id;
        Ok(app_volume_pct())
    }
}

pub fn set_volume(pct: f32, device_id: Option<&str>) -> Result<(), String> {
    #[cfg(windows)]
    return win_audio::set_volume(pct, device_id).map_err(|e| e.to_string());
    #[cfg(not(windows))]
    {
        let _ = device_id;
        set_app_volume_pct_state(pct);
        Ok(())
    }
}

pub fn list_devices() -> Vec<AudioDevice> {
    #[cfg(windows)]
    return win_audio::list_devices();
    #[cfg(not(windows))]
    Vec::new()
}

pub fn get_default_device() -> Option<AudioDevice> {
    #[cfg(windows)]
    return win_audio::get_default_device();
    #[cfg(not(windows))]
    None
}

pub fn get_spatial_capabilities(device_id: Option<&str>) -> SpatialCapabilities {
    #[cfg(windows)]
    return win_audio::get_spatial_capabilities(device_id);
    #[cfg(not(windows))]
    SpatialCapabilities::default()
}

pub fn resolve_device_name(identifier: Option<&str>) -> Option<String> {
    let id_or_name = identifier?;
    if id_or_name.is_empty() || id_or_name == "default" {
        return get_default_device().map(|d| d.name);
    }
    let devs = list_devices();
    if let Some(d) = devs.iter().find(|d| d.id == id_or_name) {
        return Some(d.name.clone());
    }
    if let Some(d) = devs.iter().find(|d| d.name.eq_ignore_ascii_case(id_or_name)) {
        return Some(d.name.clone());
    }
    if let Some(d) = devs.iter().find(|d| {
        let n_low = d.name.to_lowercase();
        let target_low = id_or_name.to_lowercase();
        n_low.contains(&target_low) || target_low.contains(&n_low)
    }) {
        return Some(d.name.clone());
    }
    Some(id_or_name.to_string())
}

/// Resolve the active Windows audio endpoint ID from the current `EngineConfig`.
pub fn effective_audio_device_id() -> Option<String> {
    let cfg = crate::engines::get_config();
    let (dev, _) = get_effective_audio_device(&cfg.audio_output_device);
    dev.map(|d| d.id)
}

/// The Windows volume of an output, 0 to 100.
pub fn windows_volume(device_id: &str) -> Result<f32, String> {
    #[cfg(windows)]
    return win_audio::windows_volume(device_id).map_err(|e| e.to_string());
    #[cfg(not(windows))]
    Err(format!("no Windows volume for {device_id}"))
}

/// Set it, and end a mute if asked to. Otherwise a muted PC stays muted.
pub fn set_windows_volume(pct: f32, unmute: bool, device_id: &str) -> Result<(), String> {
    if !pct.is_finite() {
        return Err("invalid volume".into());
    }
    #[cfg(windows)]
    return win_audio::set_windows_volume(pct, unmute, device_id).map_err(|e| e.to_string());
    #[cfg(not(windows))]
    Err(format!("no Windows volume for {device_id} ({unmute})"))
}

/// Turns the volume a phone reports into the PC's volume.
#[derive(Default)]
pub struct IphoneVolumeTracker {
    last_db: Option<f32>,
    told: Option<Told>,
    /// The phone asked for the volume again since its last report.
    asked: Option<std::time::Instant>,
    /// Where the PC's volume is, as far as phones moved it.
    pc: f32,
    /// The phone's slider was at the first while the PC's was at the second.
    met: Option<(f32, f32)>,
}

/// The volume that a phone is told to start at when it connects.
struct Told {
    db: f32,
    at: std::time::Instant,
    /// The phone has taken it on, so whatever comes next is somebody's doing.
    arrived: bool,
}

/// A phone reports the volume it was told, though not to the last digit.
const SAME_DB: f32 = 1.0;
/// How long a phone that connects may take to arrive at the volume it was told.
const ARRIVING: std::time::Duration = std::time::Duration::from_secs(3);

/// The PC's volume, 0 to 100, on AirPlay's scale: 0 is full, -30 the bottom of
/// the phone's slider, -144 silent.
pub fn volume_to_db(pct: f32) -> f32 {
    if pct <= 0.0 { -144.0 } else { -30.0 + 30.0 * pct.min(100.0) / 100.0 }
}

fn db_to_volume(db: f32) -> f32 {
    ((db + 30.0) / 30.0 * 100.0).clamp(0.0, 100.0)
}

impl IphoneVolumeTracker {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// A phone connected and is told to start at `db`; the PC's volume is `pc`.
    /// They differ when the PC's was changed too late to tell the phone.
    pub fn connected(&mut self, db: f32, pc: f32) {
        let told = Told { db, at: std::time::Instant::now(), arrived: false };
        *self = Self { told: Some(told), pc, met: Some((db_to_volume(db), pc)), ..Self::default() };
    }

    /// The phone asked again, and got the answer from when it connected.
    pub fn asked_again(&mut self) {
        self.asked = Some(std::time::Instant::now());
    }

    /// `db` is only the phone taking on a volume. Nobody turned anything.
    fn is_echo(&mut self, db: f32) -> bool {
        let asked = self.asked.take().is_some_and(|at| at.elapsed() < ARRIVING);
        let Some(told) = self.told.as_mut() else { return false };
        let same = (db - told.db).abs() <= SAME_DB;
        let echo = (same && (self.last_db.is_none() || asked)) || (!told.arrived && told.at.elapsed() < ARRIVING);
        told.arrived |= same || !echo;
        echo
    }

    /// Where the PC's volume belongs when the phone's is at `phone`. Both have
    /// the same ends. In between they only differ if they did from the start.
    fn pc_volume(&self, phone: f32) -> f32 {
        match self.met {
            Some((from, pc)) if (from - pc).abs() >= 0.5 && phone > 0.0 => {
                if phone < from {
                    pc * phone / from
                } else if from < 100.0 {
                    pc + (100.0 - pc) * (phone - from) / (100.0 - from)
                } else {
                    pc
                }
            }
            _ => phone,
        }
    }

    /// Where the PC's volume belongs, 0 to 100, for the `db` AirPlay sent: 0 is
    /// full, -30 the bottom of the phone's slider, -144 silent. The flag says
    /// that the phone was turned up. None when the phone only repeats itself,
    /// as it does on a skip, or takes on the volume it was told: a volume
    /// changed on the PC meanwhile stays.
    pub fn next_volume(&mut self, db: f32) -> Option<(f32, bool)> {
        if !db.is_finite() || self.last_db.is_some_and(|last| (db - last).abs() <= 0.05) {
            return None;
        }
        let echo = self.is_echo(db);
        let before = self.last_db.or(self.told.as_ref().map(|told| told.db));
        self.last_db = Some(db);
        if echo {
            self.met = Some((db_to_volume(db), self.pc));
            return None;
        }
        self.pc = self.pc_volume(db_to_volume(db));
        Some((self.pc, before.is_some_and(|before| db > before)))
    }
}

static IPHONE_VOL_TRACKER: once_cell::sync::Lazy<std::sync::Mutex<IphoneVolumeTracker>> =
    once_cell::sync::Lazy::new(|| std::sync::Mutex::new(IphoneVolumeTracker::default()));

/// A phone connected and is told to start at `told`, 0 to 100. Until somebody
/// turns it there, the PC's volume stays as it is.
pub fn phone_connected(told: f32) {
    let pc = phone_start_volume().unwrap_or(told);
    IPHONE_VOL_TRACKER.lock().unwrap().connected(volume_to_db(told), pc);
}

pub fn phone_asked_volume_again() {
    IPHONE_VOL_TRACKER.lock().unwrap().asked_again();
}

/// The Windows volume of the output that a phone's sound will come from.
pub fn phone_start_volume() -> Option<f32> {
    windows_volume(&effective_audio_device_id()?).ok()
}

/// A phone that is about to play music asks what volume to start at, in dB.
pub fn music_start_volume() -> f32 {
    let pc = phone_start_volume().unwrap_or(100.0);
    let db = volume_to_db(pc);
    IPHONE_VOL_TRACKER.lock().unwrap().connected(db, pc);
    db
}

/// Music starts. Most phones have asked for the volume just before.
pub fn music_started() {
    let just_asked = |t: &Told| t.at.elapsed() < std::time::Duration::from_secs(10);
    if !IPHONE_VOL_TRACKER.lock().unwrap().told.as_ref().is_some_and(just_asked) {
        music_start_volume();
    }
}

/// A change up to this many points is made at once, a larger one glides.
const VOLUME_AT_ONCE: f32 = 10.0;
const GLIDE: std::time::Duration = std::time::Duration::from_millis(400);
const GLIDE_STEP: std::time::Duration = std::time::Duration::from_millis(15);

/// Where a glide is, `done` being 0 to 1: fast at first, soft at the end.
fn glide_at(from: f32, to: f32, done: f32) -> f32 {
    if done >= 1.0 {
        return to;
    }
    to + (from - to) * (1.0 - done).powi(3)
}

/// A volume the phone asked for.
struct PhoneVolume {
    target: f32,
    unmute: bool,
    sound: PhoneSound,
}

impl PhoneVolume {
    /// The newest value counts, but a mute ended on the way there stays ended.
    fn take_over(&mut self, newer: PhoneVolume) {
        *self = PhoneVolume { unmute: self.unmute || newer.unmute, ..newer };
    }
}

/// Moves the Windows volume to wherever the phone's is. Has a thread of its
/// own, since finding the output takes longer than a drag on the phone takes to
/// send the next value: what came meanwhile is skipped.
fn follow_phone_volume(app: AppHandle, changes: std::sync::mpsc::Receiver<PhoneVolume>) {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::{Duration, Instant};
    let mut output: Option<(String, PhoneSound, Instant)> = None;
    let mut newer = None;
    while let Some(mut wanted) = newer.take().or_else(|| changes.recv().ok()) {
        while let Ok(newer) = changes.try_recv() {
            wanted.take_over(newer);
        }
        // Looked up again after a rest, and whenever Windows refuses it.
        let id = match output.take() {
            Some((id, sound, used)) if sound == wanted.sound && used.elapsed() < Duration::from_secs(2) => id,
            _ => match effective_audio_device_id() {
                Some(id) => id,
                None => continue,
            },
        };
        let Ok(from) = windows_volume(&id) else { continue };
        let to = wanted.target;
        if (to - from).abs() >= 0.5 {
            let _ = app.emit("audio://pc-volume", serde_json::json!({ "volume": to }));
        }
        let started = Instant::now();
        let mut done = if (to - from).abs() <= VOLUME_AT_ONCE { 1.0 } else { 0.0 };
        while set_windows_volume(glide_at(from, to, done), wanted.unmute, &id).is_ok() {
            if done >= 1.0 {
                output = Some((id, wanted.sound, Instant::now()));
                break;
            }
            match changes.recv_timeout(GLIDE_STEP) {
                Ok(change) => {
                    newer = Some(change);
                    output = Some((id, wanted.sound, Instant::now()));
                    break;
                }
                Err(RecvTimeoutError::Timeout) => done = started.elapsed().as_secs_f32() / GLIDE.as_secs_f32(),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

/// Where the phone's sound comes out: music plays through Mirr itself, a
/// mirrored screen's sound through the mirroring engine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PhoneSound {
    Music,
    Mirroring,
}

/// Give the PC the volume the phone reports (`db` from AirPlay 1/2), on the
/// output its sound comes from. Mirr's own volume (its slider) stays as it is.
/// Returns where the Windows volume goes, or None when the phone only repeats itself.
pub fn apply_iphone_volume_db(app: &AppHandle, db: f32, sound: PhoneSound) -> Option<f32> {
    static CHANGES: once_cell::sync::OnceCell<std::sync::mpsc::Sender<PhoneVolume>> = once_cell::sync::OnceCell::new();
    let (target, louder) = IPHONE_VOL_TRACKER.lock().unwrap().next_volume(db)?;
    let changes = CHANGES.get_or_init(|| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let app = app.clone();
        std::thread::spawn(move || follow_phone_volume(app, receiver));
        sender
    });
    // Only turning the phone up ends a mute: a muted PC never gets loud by itself.
    changes.send(PhoneVolume { target, unmute: louder && target > 0.0, sound }).ok()?;
    Some(target)
}

/// The output that the phone's sound comes from: the one chosen in Mirr, or
/// else the one Windows uses.
pub fn get_effective_audio_device(configured_device: &str) -> (Option<AudioDevice>, SpatialCapabilities) {
    let devs = list_devices();
    let def_dev = devs.iter().find(|d| d.is_default).cloned();

    // 1. If user explicitly specified a non-default device, respect it
    if !configured_device.is_empty() && configured_device != "default" {
        if let Some(d) = devs.iter().find(|d| d.id == configured_device || d.name == configured_device).cloned() {
            let caps = get_spatial_capabilities(Some(&d.id));
            return (Some(d), caps);
        }
    }

    // 2. Fall back to Windows default device
    if let Some(ref def) = def_dev {
        let caps = get_spatial_capabilities(Some(&def.id));
        return (Some(def.clone()), caps);
    }

    (None, get_spatial_capabilities(None))
}

static WATCHER_RUNNING: AtomicBool = AtomicBool::new(false);

/// Watcher thread that checks for Windows default audio device changes
/// and notifies the frontend or auto-switches playback if enabled.
pub fn ensure_watcher(app: AppHandle) {
    if WATCHER_RUNNING.swap(true, Ordering::SeqCst) {
        return; // already started
    }

    std::thread::spawn(move || {
        #[cfg(windows)]
        let _watcher_com = win_audio::ComGuard::new();

        let mut last_default_id: Option<String> = None;
        let mut last_device_ids: Vec<String> = Vec::new();
        let mut last_volume: f32 = -1.0;
        let mut last_effective_id: Option<String> = None;
        let mut last_spatial: Option<SpatialCapabilities> = None;

        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if !WATCHER_RUNNING.load(Ordering::Relaxed) {
                break;
            }

            // Keep UxPlay sidecar per-process session volume synced with Mirr's app volume
            // (never polls or modifies Windows system master volume).
            let poll_dev_id = effective_audio_device_id();
            let cur_app_vol = app_volume_pct();
            #[cfg(windows)]
            if crate::embed::engine_pid() != 0 {
                let _ = win_audio::set_volume(cur_app_vol, poll_dev_id.as_deref());
            }
            if let Some(volume) = poll_dev_id.as_deref().and_then(|id| windows_volume(id).ok()) {
                crate::engines::keep_start_volume(&app, volume);
            }
            if (cur_app_vol - last_volume).abs() >= 0.5 {
                last_volume = cur_app_vol;
                let _ = app.emit("audio://volume-changed", serde_json::json!({ "volume": cur_app_vol }));
            }

            let current_default = get_default_device();
            let current_devices = list_devices();
            let current_ids: Vec<String> = current_devices.iter().map(|d| d.id.clone()).collect();

            let devices_changed = current_ids != last_device_ids;
            if devices_changed {
                last_device_ids = current_ids;
            }

            let cfg = crate::engines::get_config();
            let (effective_device, current_spatial) = get_effective_audio_device(&cfg.audio_output_device);
            let effective_id = effective_device.as_ref().map(|d| d.id.clone());

            let effective_changed = match &last_effective_id {
                None => {
                    last_effective_id = effective_id.clone();
                    false
                }
                Some(prev) => Some(prev) != effective_id.as_ref(),
            };

            let spatial_changed = match &last_spatial {
                None => {
                    last_spatial = Some(current_spatial.clone());
                    false
                }
                Some(prev) => prev != &current_spatial,
            };

            if effective_changed || spatial_changed {
                last_effective_id = effective_id.clone();
                last_spatial = Some(current_spatial.clone());
                println!(
                    "[audio] Effective endpoint changed: {:?} (Dolby Atmos={}, Tech={}, Channels={})",
                    effective_device.as_ref().map(|d| &d.name),
                    current_spatial.is_dolby_atmos,
                    current_spatial.spatial_technology,
                    current_spatial.max_channels
                );
                let _ = app.emit(
                    "audio://spatial-changed",
                    serde_json::json!({
                        "spatial": current_spatial,
                        "device": effective_device,
                    }),
                );
                if cfg.auto_switch_audio_output {
                    if crate::engines::is_airplay_receiver_running() {
                        let _ = crate::engines::restart_airplay_receiver(&app);
                    }
                    if crate::airplay2::is_running() {
                        crate::airplay2::stop(Some(&app));
                        let _ = crate::airplay2::start(app.clone());
                    }
                }
            }

            if let Some(ref def) = current_default {
                let default_changed = match &last_default_id {
                    None => {
                        last_default_id = Some(def.id.clone());
                        false
                    }
                    Some(last_id) => last_id != &def.id,
                };

                if default_changed {
                    last_default_id = Some(def.id.clone());
                    println!(
                        "[audio] Windows default audio output changed to: {} ({}) [Dolby Atmos: {}]",
                        def.name, def.id, def.is_dolby_atmos
                    );

                    let cfg = crate::engines::get_config();
                    if cfg.auto_switch_audio_output && !effective_changed && !spatial_changed {
                        println!(
                            "[audio] Auto-switch enabled: automatically switching playback to {}",
                            def.name
                        );
                        let _ = app.emit(
                            "audio://device-switched",
                            serde_json::json!({
                                "device": def,
                                "auto": true,
                            }),
                        );
                        if crate::engines::is_airplay_receiver_running() {
                            let _ = crate::engines::restart_airplay_receiver(&app);
                        }
                        if crate::airplay2::is_running() {
                            crate::airplay2::stop(Some(&app));
                            let _ = crate::airplay2::start(app.clone());
                        }
                    }

                    // Always notify frontend of default device change and full device list
                    let _ = app.emit(
                        "audio://default-changed",
                        serde_json::json!({
                            "device": def,
                            "devices": current_devices,
                            "autoSwitched": cfg.auto_switch_audio_output,
                            "spatial": current_spatial,
                            "effectiveDevice": effective_device,
                        }),
                    );
                } else if devices_changed {
                    // Devices plugged in / removed, notify frontend so dropdown is fresh
                    let _ = app.emit(
                        "audio://devices-changed",
                        serde_json::json!({
                            "devices": current_devices,
                            "spatial": current_spatial,
                            "effectiveDevice": effective_device,
                        }),
                    );
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_list_devices() {
        let devs = list_devices();
        println!("Found {} audio devices:", devs.len());
        for d in &devs {
            println!("  - {} (ID: {}, Default: {})", d.name, d.id, d.is_default);
        }
        assert!(!devs.is_empty(), "Should find at least 1 audio device on Windows");
        let def = get_default_device();
        println!("Default device: {:?}", def);
        assert!(def.is_some());

        let vol = get_volume(None);
        println!("Current system volume: {:?}", vol);
        assert!(vol.is_ok(), "Getting volume should succeed");
    }

    #[test]
    fn test_uxplay_with_device() {
        let devs = list_devices();
        if let Some(dev) = devs.first() {
            let mut cmd = std::process::Command::new(
                r"C:\Program Files (x86)\uxplay-windows\_internal\bin\uxplay.exe",
            );
            let sink_arg = format!("wasapisink device=\"{}\"", dev.id);
            cmd.args(["-as", &sink_arg, "-h"]);
            let output = cmd.output().expect("failed to run uxplay");
            println!("UxPlay -h with {}: status={:?}", sink_arg, output.status);
            assert!(output.status.success());
        }
    }

    #[test]
    fn test_spatial_capabilities_detection() {
        let devs = list_devices();
        println!("Checking spatial capabilities for {} devices:", devs.len());
        for d in &devs {
            println!(
                "  - {}: spatial={}, dolby_atmos={}, tech='{}'",
                d.name, d.supports_spatial, d.is_dolby_atmos, d.spatial_technology
            );
        }
        assert!(!devs.is_empty(), "Audio devices must be found");

        let default_spatial = get_spatial_capabilities(None);
        println!("Default spatial capabilities: {:?}", default_spatial);
        assert!(default_spatial.max_channels >= 1);

        // Not every PC has Dolby: the list and a look at the device itself must agree
        if let Some(speakers) = devs.iter().find(|d| d.name.contains("Speakers") || d.name.contains("Realtek")) {
            println!("Testing Laptop Speakers specifically: {:?}", speakers);
            let speaker_caps = get_spatial_capabilities(Some(&speakers.id));
            println!("Speaker spatial capabilities: {:?}", speaker_caps);
            assert_eq!(speaker_caps.is_dolby_atmos, speakers.is_dolby_atmos, "The list and the device must agree on Dolby Atmos");
            assert_eq!(speaker_caps.is_spatial_supported, speakers.supports_spatial, "The list and the device must agree on spatial audio");
            assert!(speaker_caps.is_spatial_supported || !speaker_caps.is_dolby_atmos, "Dolby Atmos is spatial audio");
        }
    }

    #[test]
    fn test_spatial_capabilities_serde() {
        let caps = SpatialCapabilities {
            is_spatial_supported: true,
            is_dolby_atmos: true,
            spatial_technology: "Dolby Atmos (Hardware / DAX3)".to_string(),
            active_format: "DolbyAtmosForSpeakers".to_string(),
            max_channels: 8,
        };
        let json_str = serde_json::to_string(&caps).expect("Must serialize to json");
        assert!(json_str.contains("isDolbyAtmos"));
        assert!(json_str.contains("spatialTechnology"));
        let decoded: SpatialCapabilities = serde_json::from_str(&json_str).expect("Must deserialize");
        assert_eq!(caps, decoded);
    }

    #[test]
    fn test_device_name_resolution_and_effective_endpoint() {
        let devs = list_devices();
        assert!(!devs.is_empty());
        let first = &devs[0];

        // Resolving by ID should return the name
        let resolved = resolve_device_name(Some(&first.id));
        assert_eq!(resolved, Some(first.name.clone()));

        // Resolving by name should return the name
        let resolved_name = resolve_device_name(Some(&first.name));
        assert_eq!(resolved_name, Some(first.name.clone()));

        // Resolving "default" should return the default device name
        let def_name = resolve_device_name(Some("default"));
        assert!(def_name.is_some());

        // Test querying spatial capabilities by friendly name instead of ID
        let caps_by_name = get_spatial_capabilities(Some(&first.name));
        let caps_by_id = get_spatial_capabilities(Some(&first.id));
        assert_eq!(caps_by_name.is_dolby_atmos, caps_by_id.is_dolby_atmos);
        assert_eq!(caps_by_name.is_spatial_supported, caps_by_id.is_spatial_supported);

        // The output that Windows uses, whether or not another one has Dolby
        let (eff_dev, eff_caps) = get_effective_audio_device("default");
        let def_dev = get_default_device();
        assert_eq!(eff_dev.map(|d| d.id), def_dev.as_ref().map(|d| d.id.clone()));
        assert_eq!(eff_caps.is_dolby_atmos, get_spatial_capabilities(def_dev.as_ref().map(|d| d.id.as_str())).is_dolby_atmos);

        // A choice in Mirr's settings still counts
        for dev in &devs {
            assert_eq!(get_effective_audio_device(&dev.id).0.map(|d| d.id), Some(dev.id.clone()));
        }
    }

    #[test]
    fn test_iphone_volume_becomes_the_pc_volume() {
        let mut tracker = IphoneVolumeTracker::default();
        let mut pct = |db| tracker.next_volume(db).map(|(pct, louder)| (pct.round() as i32, louder));

        // The first value of a session counts, but isn't "turned up"
        assert_eq!(pct(-20.0), Some((33, false)));
        // One press on the phone is a sixteenth of its slider
        assert_eq!(pct(-18.125), Some((40, true)));
        assert_eq!(pct(-20.0), Some((33, false)));
        // A repeat leaves a volume changed on the PC alone
        assert_eq!(pct(-20.0), None);
        // Both ends, and silent
        assert_eq!(pct(0.0), Some((100, true)));
        assert_eq!(pct(-30.0), Some((0, false)));
        assert_eq!(pct(-144.0), Some((0, false)));
        assert_eq!(pct(-15.0), Some((50, true)));

        // The next session starts afresh
        tracker.reset();
        assert_eq!(tracker.next_volume(-15.0), Some((50.0, false)));
    }

    #[test]
    fn test_connecting_leaves_the_pc_volume_alone() {
        let round = |change: Option<(f32, bool)>| change.map(|(pct, louder)| (pct.round() as i32, louder));
        let long_ago = std::time::Instant::now().checked_sub(ARRIVING * 2).unwrap();
        let start = volume_to_db(40.0);
        assert_eq!((start, volume_to_db(100.0), volume_to_db(0.0)), (-18.0, 0.0, -144.0));

        let mut tracker = IphoneVolumeTracker::default();
        tracker.next_volume(-3.0); // from the session before
        tracker.connected(start, 40.0);
        assert_eq!(tracker.next_volume(-18.01), None, "the phone takes on what it was told");
        assert_eq!(round(tracker.next_volume(-16.125)), Some((46, true)), "one press, right after that");
        assert_eq!(round(tracker.next_volume(-144.0)), Some((0, false)), "silent");
        assert_eq!(round(tracker.next_volume(start)), Some((40, true)), "back to where it began");

        // One that reports nothing until somebody turns it, much later
        tracker.connected(start, 40.0);
        tracker.told.as_mut().unwrap().at = long_ago;
        assert_eq!(round(tracker.next_volume(-15.0)), Some((50, true)));
        // One that asks again and gets the old answer: the PC stays at 50
        tracker.asked_again();
        assert_eq!(tracker.next_volume(start), None);
        assert!(tracker.next_volume(-16.0).is_some_and(|(pct, louder)| louder && pct > 50.0));
    }

    #[test]
    fn test_a_start_volume_that_is_out_of_date_is_never_applied() {
        let start = volume_to_db(25.0);
        let after = |db: f32| {
            let mut tracker = IphoneVolumeTracker::default();
            tracker.connected(start, 60.0);
            assert_eq!(tracker.next_volume(start), None);
            tracker.next_volume(db).unwrap()
        };
        // Louder is louder than the PC was, and softer is softer
        assert!((60.5..65.0).contains(&after(start + 1.875).0));
        assert!((40.0..59.5).contains(&after(start - 1.875).0));
        assert_eq!((after(0.0).0, after(-144.0).0), (100.0, 0.0), "both ends stay the ends");

        // A phone that comes with a volume of its own, and keeps it
        let mut tracker = IphoneVolumeTracker::default();
        tracker.connected(start, 25.0);
        assert_eq!(tracker.next_volume(0.0), None);
        tracker.told.as_mut().unwrap().at -= ARRIVING;
        assert_eq!(tracker.next_volume(-15.0), Some((12.5, false)));
    }

    #[test]
    fn test_volume_glide_goes_one_way_and_arrives() {
        for (from, to) in [(10.0, 80.0), (90.0, 0.0)] {
            let path: Vec<f32> = (0..=20).map(|step| glide_at(from, to, step as f32 / 20.0)).collect();
            assert_eq!((path[0], path[20], glide_at(from, to, 1.3)), (from, to, to));
            assert!(path.windows(2).all(|p| (p[1] > p[0]) == (to > from) && p[1] != p[0]));
        }
    }

    #[test]
    fn test_newest_phone_volume_wins_and_keeps_a_mute_ended() {
        let at = |target, unmute| PhoneVolume { target, unmute, sound: PhoneSound::Music };
        let mut wanted = at(40.0, true);
        wanted.take_over(at(33.0, false));
        assert_eq!((wanted.target, wanted.unmute), (33.0, true));
    }

    #[test]
    fn test_windows_volume_reads_and_rejects_unknown_outputs() {
        assert!(windows_volume("{no-such-output}").is_err());
        assert!(set_windows_volume(f32::NAN, false, "{no-such-output}").is_err());
        assert!(set_windows_volume(50.0, false, "{no-such-output}").is_err());
        if let Some(device) = get_default_device() {
            assert!((0.0..=100.0).contains(&windows_volume(&device.id).unwrap()));
        }
    }

    #[test]
    fn test_propvariant_guard_clears_on_drop() {
        #[cfg(windows)]
        {
            let guard = win_audio::PropVariantGuard::new();
            assert_eq!(guard.to_string(), None);
            drop(guard);
        }
    }

    #[test]
    fn test_propvariant_guard_live_device_properties() {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Com::*;
            use windows::Win32::Media::Audio::*;
            let _com = win_audio::ComGuard::new();
            let enumerator: windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL);
            if let Ok(enumerator) = enumerator {
                if let Ok(dev) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) {
                    if let Ok(store) = dev.OpenPropertyStore(STGM_READ) {
                        let pv_res = store.GetValue(&win_audio::PKEY_DEVICE_FRIENDLY_NAME).map(win_audio::PropVariantGuard);
                        if let Ok(pv) = pv_res {
                            let name = pv.to_string();
                            assert!(name.is_some());
                            drop(pv);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn test_com_guard_balances_fresh_thread() {
        #[cfg(windows)]
        {
            let handle = std::thread::spawn(|| {
                let guard = win_audio::ComGuard::new();
                assert!(guard.should_uninitialize(), "Fresh thread must initialize COM with S_OK");
                drop(guard);

                // Subsequent initialization must succeed again as S_OK because previous guard uninitialized it
                let guard2 = win_audio::ComGuard::new();
                assert!(guard2.should_uninitialize(), "Second guard must re-initialize with S_OK");
                drop(guard2);
            });
            handle.join().unwrap();
        }
    }

    #[test]
    fn test_com_guard_nested_mta_returns_s_false_and_balances() {
        #[cfg(windows)]
        {
            let handle = std::thread::spawn(|| {
                let outer = win_audio::ComGuard::new();
                assert!(outer.should_uninitialize(), "Outer guard got S_OK");
                let inner = win_audio::ComGuard::new();
                assert!(inner.should_uninitialize(), "Inner guard got S_FALSE (still balanced)");
                drop(inner);
                drop(outer);
            });
            handle.join().unwrap();
        }
    }

    #[test]
    fn test_com_guard_sta_preservation() {
        #[cfg(windows)]
        {
            let handle = std::thread::spawn(|| {
                unsafe {
                    use windows::Win32::System::Com::*;
                    // Pre-initialize thread as STA (Apartment threaded)
                    let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                    assert!(hr.is_ok());

                    // ComGuard requesting MTA must receive RPC_E_CHANGED_MODE
                    let guard = win_audio::ComGuard::new();
                    assert!(!guard.should_uninitialize(), "Guard must NOT uninitialize when RPC_E_CHANGED_MODE");
                    drop(guard);

                    // Thread must still be valid STA apartment
                    CoUninitialize();
                }
            });
            handle.join().unwrap();
        }
    }

    #[test]
    fn test_com_guard_early_return_unwinds_correctly() {
        #[cfg(windows)]
        {
            fn early_err_helper() -> windows::core::Result<()> {
                let _com = win_audio::ComGuard::new();
                windows::core::Result::Err(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
                Ok(())
            }

            let handle = std::thread::spawn(|| {
                let res = early_err_helper();
                assert!(res.is_err());

                // Verify COM apartment was properly uninitialized by checking that a fresh CoInitializeEx yields S_OK
                unsafe {
                    use windows::Win32::System::Com::*;
                    use windows::Win32::Foundation::S_OK;
                    let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                    assert_eq!(hr, S_OK, "COM must have been uninitialized after early error return");
                    CoUninitialize();
                }
            });
            handle.join().unwrap();
        }
    }

    #[test]
    fn test_app_volume_and_pause_gain_controls_app_only() {
        let prev = app_volume_pct();
        let prev_paused = is_app_paused();

        set_app_paused(false);
        assert_eq!(set_app_volume_pct_state(0.0), 0.0);
        assert_eq!(app_volume_gain(), 0.0);

        assert_eq!(set_app_volume_pct_state(50.0), 50.0);
        assert!((app_volume_gain() - 0.25).abs() < 1e-4);

        assert_eq!(set_app_volume_pct_state(100.0), 100.0);
        assert!((app_volume_gain() - 1.0).abs() < 1e-4);

        // Pausing immediately silences Mirr audio output without altering stored app volume
        set_app_paused(true);
        assert_eq!(app_volume_gain(), 0.0);
        assert_eq!(app_volume_pct(), 100.0);

        // A hush silences it too, only while one is held
        set_app_paused(false);
        let (first, second) = (hush(), hush());
        drop(first);
        assert_eq!(app_volume_gain(), 0.0);
        drop(second);
        assert!((app_volume_gain() - 1.0).abs() < 1e-4);

        // NaN and out-of-range values clamp cleanly
        set_app_paused(false);
        assert_eq!(set_app_volume_pct_state(f32::NAN), 0.0);
        assert_eq!(set_app_volume_pct_state(150.0), 100.0);

        // Restore prior state
        set_app_volume_pct_state(prev);
        set_app_paused(prev_paused);
    }
}
