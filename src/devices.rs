use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Once, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const DEVICE_CACHE_TTL: Duration = Duration::from_secs(2);
const SNAPSHOT_STABILITY_ATTEMPTS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceSnapshot {
    pub volumes: Vec<StorageVolume>,
    pub portable_devices: Vec<PortableDevice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeKind {
    Usb,
    Removable,
    Fixed,
    Optical,
    Network,
    Other,
}

impl VolumeKind {
    #[allow(dead_code)]
    pub fn is_removable(self) -> bool {
        matches!(self, Self::Usb | Self::Removable)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageVolume {
    pub path: std::path::PathBuf,
    pub volume_name: Option<String>,
    pub device_name: Option<String>,
    pub kind: VolumeKind,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

impl StorageVolume {
    pub fn capacity_label(&self) -> Option<String> {
        let free = self.free_bytes?;
        let total = self.total_bytes?;
        Some(format!(
            "{} 可用 / {}",
            crate::fs::format_size(free),
            crate::fs::format_size(total)
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableDevice {
    pub name: String,
    pub shell_path: String,
}

/// A stable, URL-safe identity for a portable device. It uses the user-visible name as a
/// readable slug plus a short hash of the PnP/shell identity, so twin phones stay distinct.
pub fn portable_device_id(device: &PortableDevice) -> String {
    portable_device_key(&device.name, &device.shell_path)
}

/// Builds the stable identity used by portable-device Core API responses.
pub fn portable_device_key(name: &str, pnp_id: &str) -> String {
    use sha2::{Digest, Sha256};

    let mut slug = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    let hash = Sha256::digest(pnp_id.to_ascii_lowercase().as_bytes());
    let tail = hash[..3]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if slug.is_empty() {
        format!("device-{tail}")
    } else {
        format!("{slug}-{tail}")
    }
}

/// Whether a WPD PnP instance is a real portable device rather than a mass-storage drive already
/// shown as a drive letter. Windows exposes USB sticks and card readers through WPD's bus
/// enumerator (`SWD#WPDBUSENUM...`); phones and cameras come from the USB stack.
pub fn is_portable_device_instance_id(instance_id: &str) -> bool {
    let id = instance_id
        .trim()
        .trim_start_matches(['\\', '?'])
        .to_ascii_lowercase();
    !id.starts_with("swd#wpdbusenum")
}

struct CacheEntry {
    snapshot: Arc<DeviceSnapshot>,
    identity: platform::DeviceIdentity,
    revision: u64,
    refreshed_at: Instant,
}

struct DeviceCache {
    entry: Mutex<Option<CacheEntry>>,
    refresh_lock: Mutex<()>,
    revision: AtomicU64,
    pending_wake: Mutex<bool>,
    wake: Condvar,
    started: Once,
    _watcher: OnceLock<platform::DeviceWatcher>,
}

impl DeviceCache {
    fn new() -> Self {
        Self {
            entry: Mutex::new(None),
            refresh_lock: Mutex::new(()),
            revision: AtomicU64::new(0),
            pending_wake: Mutex::new(false),
            wake: Condvar::new(),
            started: Once::new(),
            _watcher: OnceLock::new(),
        }
    }

    fn ensure_started(&'static self) {
        self.started.call_once(|| {
            match platform::DeviceWatcher::new(self) {
                Ok(watcher) => {
                    let _ = self._watcher.set(watcher);
                }
                Err(error) => {
                    eprintln!(
                        "device watcher unavailable; relying on identity checks and refresh: {error}"
                    );
                }
            }
            if let Err(error) = thread::Builder::new()
                .name("kite-device-cache".to_string())
                .spawn(move || self.run_background_refresh())
            {
                eprintln!("device cache background refresh unavailable: {error}");
            }
        });
    }

    #[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
    fn signal_change(&self) {
        *self
            .pending_wake
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = true;
        self.revision.fetch_add(1, Ordering::AcqRel);
        self.wake.notify_one();
    }

    fn run_background_refresh(&self) {
        loop {
            let pending = self
                .pending_wake
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let _ = self
                .wake
                .wait_timeout_while(pending, DEVICE_CACHE_TTL, |pending| !*pending)
                .unwrap_or_else(|error| error.into_inner());
            *self
                .pending_wake
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = false;
            let _ = self.refresh(true);
        }
    }

    fn current_snapshot(&self, identity: platform::DeviceIdentity) -> Option<Arc<DeviceSnapshot>> {
        let entry = self.entry.lock().unwrap_or_else(|error| error.into_inner());
        let entry = entry.as_ref()?;
        (entry.revision == self.revision.load(Ordering::Acquire)
            && entry.identity == identity
            && entry.refreshed_at.elapsed() < DEVICE_CACHE_TTL)
            .then(|| entry.snapshot.clone())
    }

    fn refresh(&self, force: bool) -> Arc<DeviceSnapshot> {
        let _refresh = self
            .refresh_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        if !force {
            let identity = platform::snapshot_identity();
            if let Some(snapshot) = self.current_snapshot(identity) {
                return snapshot;
            }
        }

        for _ in 0..SNAPSHOT_STABILITY_ATTEMPTS {
            let revision_before = self.revision.load(Ordering::Acquire);
            let identity_before = platform::snapshot_identity();
            let snapshot = Arc::new(platform::snapshot());
            let identity_after = platform::snapshot_identity();
            let revision_after = self.revision.load(Ordering::Acquire);
            if identity_before != identity_after || revision_before != revision_after {
                continue;
            }

            *self.entry.lock().unwrap_or_else(|error| error.into_inner()) = Some(CacheEntry {
                snapshot: snapshot.clone(),
                identity: identity_after,
                revision: revision_after,
                refreshed_at: Instant::now(),
            });
            return snapshot;
        }

        // If devices are changing continuously, return an un-cached fresh result rather than
        // publishing a snapshot that is known to be inconsistent with a concurrent event.
        Arc::new(platform::snapshot())
    }
}

static DEVICE_CACHE: OnceLock<DeviceCache> = OnceLock::new();

fn device_cache() -> &'static DeviceCache {
    DEVICE_CACHE.get_or_init(DeviceCache::new)
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{
        DeviceCache, DeviceSnapshot, PortableDevice, StorageVolume, VolumeKind,
        is_portable_device_instance_id,
    };
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::path::{Path, PathBuf};
    use std::ptr;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Device_IDW, CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
        CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
        CM_Register_Notification, CM_Unregister_Notification, DIGCF_PRESENT, GUID_DEVCLASS_WPD,
        HCMNOTIFICATION, SP_DEVINFO_DATA, SPDRP_DEVICEDESC, SPDRP_FRIENDLYNAME,
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
        SetupDiGetDeviceRegistryPropertyW,
    };
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        BusTypeUsb, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        GetVolumeNameForVolumeMountPointW, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        GUID_DEVINTERFACE_VOLUME, IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery,
        STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
    };

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_CDROM: u32 = 5;
    const ERROR_SUCCESS: u32 = 0;
    const GUID_DEVINTERFACE_WPD: windows_sys::core::GUID =
        windows_sys::core::GUID::from_u128(0x6ac27878_a6fa_4155_ba85_f98f491d4f33);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct DeviceIdentity(u128);

    pub struct DeviceWatcher {
        notifications: Vec<usize>,
    }

    impl DeviceWatcher {
        pub fn new(cache: &'static DeviceCache) -> Result<Self, String> {
            let mut notifications = Vec::new();
            let mut errors = Vec::new();
            for guid in [GUID_DEVINTERFACE_VOLUME, GUID_DEVINTERFACE_WPD] {
                match register_interface_notification(guid, cache) {
                    Ok(notification) => notifications.push(notification as usize),
                    Err(error) => errors.push(error),
                }
            }
            if notifications.is_empty() {
                return Err(errors.join("; "));
            }
            Ok(Self { notifications })
        }
    }

    impl Drop for DeviceWatcher {
        fn drop(&mut self) {
            for notification in &self.notifications {
                unsafe {
                    CM_Unregister_Notification(*notification as HCMNOTIFICATION);
                }
            }
        }
    }

    fn register_interface_notification(
        class_guid: windows_sys::core::GUID,
        cache: &'static DeviceCache,
    ) -> Result<HCMNOTIFICATION, String> {
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            Flags: 0,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            Reserved: 0,
            u: CM_NOTIFY_FILTER_0 {
                DeviceInterface: CM_NOTIFY_FILTER_0_0 {
                    ClassGuid: class_guid,
                },
            },
        };
        let mut notification = ptr::null_mut();
        let result = unsafe {
            CM_Register_Notification(
                &filter,
                cache as *const DeviceCache as *const c_void,
                Some(device_notification),
                &mut notification,
            )
        };
        if result == ERROR_SUCCESS {
            Ok(notification)
        } else {
            Err(format!("CM_Register_Notification failed with {result}"))
        }
    }

    unsafe extern "system" fn device_notification(
        _notification: HCMNOTIFICATION,
        context: *const c_void,
        _action: CM_NOTIFY_ACTION,
        _event_data: *const CM_NOTIFY_EVENT_DATA,
        _event_data_size: u32,
    ) -> u32 {
        if !context.is_null() {
            let cache = unsafe { &*(context.cast::<DeviceCache>()) };
            cache.signal_change();
        }
        ERROR_SUCCESS
    }

    #[derive(Default)]
    struct StorageDetails {
        bus_type: Option<i32>,
        vendor: Option<String>,
        product: Option<String>,
    }

    pub fn snapshot() -> DeviceSnapshot {
        DeviceSnapshot {
            volumes: storage_volumes(),
            portable_devices: portable_devices(),
        }
    }

    pub fn snapshot_identity() -> DeviceIdentity {
        DeviceIdentity(unsafe { GetLogicalDrives() } as u128)
    }

    pub fn is_network_path(path: &Path) -> bool {
        if crate::network::is_unc_path(path) {
            return true;
        }
        let Some(root) = path.ancestors().last() else {
            return false;
        };
        let root_text = root.as_os_str().to_string_lossy();
        if root_text.is_empty() {
            return false;
        }
        unsafe { GetDriveTypeW(wide(&root_text).as_ptr()) == DRIVE_REMOTE }
    }

    fn storage_volumes() -> Vec<StorageVolume> {
        let mask = unsafe { GetLogicalDrives() };
        let mut volumes = Vec::new();

        for index in 0..26 {
            if mask & (1 << index) == 0 {
                continue;
            }
            let letter = (b'A' + index as u8) as char;
            let root = format!("{letter}:\\");
            let root_wide = wide(&root);
            let drive_type = unsafe { GetDriveTypeW(root_wide.as_ptr()) };
            if drive_type <= 1 {
                continue;
            }

            if drive_type == DRIVE_REMOVABLE && !has_mounted_volume(&root_wide) {
                continue;
            }
            // Network and optical drives must not be queried for media or free space during a
            // device snapshot: an offline share can stall for tens of seconds, and an empty
            // optical drive can prompt for media. This PC shows their stored label instead.
            if drive_type == DRIVE_REMOTE {
                let path = PathBuf::from(root);
                let mapped = crate::network::mapped_drive_info(&path);
                volumes.push(StorageVolume {
                    path,
                    volume_name: mapped.as_ref().and_then(|info| info.label.clone()),
                    device_name: mapped
                        .as_ref()
                        .map(|info| info.unc.to_string_lossy().into_owned()),
                    kind: VolumeKind::Network,
                    free_bytes: None,
                    total_bytes: None,
                });
                continue;
            }
            if drive_type == DRIVE_CDROM {
                volumes.push(StorageVolume {
                    path: PathBuf::from(root),
                    volume_name: None,
                    device_name: None,
                    kind: VolumeKind::Optical,
                    free_bytes: None,
                    total_bytes: None,
                });
                continue;
            }

            let details = storage_details(&root_wide);
            let kind = classify_volume(drive_type, details.bus_type);
            let (free_bytes, total_bytes) = if matches!(drive_type, DRIVE_FIXED | DRIVE_REMOVABLE) {
                volume_space(&root_wide)
            } else {
                (None, None)
            };
            let device_name = combine_device_name(details.vendor, details.product);

            volumes.push(StorageVolume {
                path: PathBuf::from(root),
                volume_name: volume_label(&root_wide),
                device_name,
                kind,
                free_bytes,
                total_bytes,
            });
        }

        volumes
    }

    fn classify_volume(drive_type: u32, bus_type: Option<i32>) -> VolumeKind {
        match drive_type {
            DRIVE_REMOVABLE if bus_type == Some(BusTypeUsb) => VolumeKind::Usb,
            DRIVE_REMOVABLE => VolumeKind::Removable,
            DRIVE_FIXED if bus_type == Some(BusTypeUsb) => VolumeKind::Usb,
            DRIVE_FIXED => VolumeKind::Fixed,
            DRIVE_REMOTE => VolumeKind::Network,
            DRIVE_CDROM => VolumeKind::Optical,
            _ => VolumeKind::Other,
        }
    }

    fn has_mounted_volume(root: &[u16]) -> bool {
        let mut volume_name = [0u16; 64];
        unsafe {
            GetVolumeNameForVolumeMountPointW(
                root.as_ptr(),
                volume_name.as_mut_ptr(),
                volume_name.len() as u32,
            ) != 0
        }
    }

    fn storage_details(root: &[u16]) -> StorageDetails {
        let mut volume_name = [0u16; 64];
        if unsafe {
            GetVolumeNameForVolumeMountPointW(
                root.as_ptr(),
                volume_name.as_mut_ptr(),
                volume_name.len() as u32,
            )
        } == 0
        {
            return StorageDetails::default();
        }

        let handle = unsafe {
            CreateFileW(
                volume_name.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return StorageDetails::default();
        }

        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut buffer = [0u64; 128];
        let mut returned = 0u32;
        let result = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_STORAGE_QUERY_PROPERTY,
                (&query as *const STORAGE_PROPERTY_QUERY).cast::<c_void>(),
                size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                buffer.as_mut_ptr().cast::<c_void>(),
                size_of_val(&buffer) as u32,
                &mut returned,
                ptr::null_mut(),
            )
        };
        unsafe {
            CloseHandle(handle);
        }

        if result == 0 || returned < size_of::<STORAGE_DEVICE_DESCRIPTOR>() as u32 {
            return StorageDetails::default();
        }

        let bytes = unsafe {
            std::slice::from_raw_parts(
                buffer.as_ptr().cast::<u8>(),
                returned.min(size_of_val(&buffer) as u32) as usize,
            )
        };
        let descriptor = unsafe { &*(bytes.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>()) };

        StorageDetails {
            bus_type: Some(descriptor.BusType),
            vendor: read_ascii(bytes, descriptor.VendorIdOffset),
            product: read_ascii(bytes, descriptor.ProductIdOffset),
        }
    }

    fn combine_device_name(vendor: Option<String>, product: Option<String>) -> Option<String> {
        let vendor = vendor.filter(|value| !value.is_empty());
        let product = product.filter(|value| !value.is_empty());
        match (vendor, product) {
            (Some(vendor), Some(product)) if !vendor.eq_ignore_ascii_case(&product) => {
                Some(format!("{vendor} {product}"))
            }
            (Some(value), _) | (_, Some(value)) => Some(value),
            _ => None,
        }
    }

    fn read_ascii(bytes: &[u8], offset: u32) -> Option<String> {
        let start = offset as usize;
        if start == 0 || start >= bytes.len() {
            return None;
        }
        let end = bytes[start..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|position| start + position)
            .unwrap_or(bytes.len());
        let value = String::from_utf8_lossy(&bytes[start..end])
            .trim()
            .to_string();
        (!value.is_empty()).then_some(value)
    }

    fn volume_label(root: &[u16]) -> Option<String> {
        let mut name = [0u16; 261];
        let result = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
            )
        };
        if result == 0 {
            return None;
        }
        let value = utf16_string(&name);
        (!value.is_empty()).then_some(value)
    }

    fn volume_space(root: &[u16]) -> (Option<u64>, Option<u64>) {
        let mut free = 0u64;
        let mut total = 0u64;
        let result =
            unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, ptr::null_mut()) };
        if result == 0 {
            (None, None)
        } else {
            (Some(free), Some(total))
        }
    }

    fn portable_devices() -> Vec<PortableDevice> {
        let devices = unsafe {
            SetupDiGetClassDevsW(
                &GUID_DEVCLASS_WPD,
                ptr::null(),
                ptr::null_mut(),
                DIGCF_PRESENT,
            )
        };
        if devices == -1 {
            return Vec::new();
        }

        let mut result = Vec::new();
        let mut index = 0u32;
        loop {
            let mut info = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            if unsafe { SetupDiEnumDeviceInfo(devices, index, &mut info) } == 0 {
                break;
            }

            let name = device_registry_string(devices, &info, SPDRP_FRIENDLYNAME)
                .or_else(|| device_registry_string(devices, &info, SPDRP_DEVICEDESC));
            let instance_id = device_instance_id(&info);
            if let (Some(name), Some(instance_id)) = (name, instance_id)
                && !name.is_empty()
                && is_portable_device_instance_id(&instance_id)
            {
                let shell_path = portable_shell_path(&instance_id);
                if !result
                    .iter()
                    .any(|device: &PortableDevice| device.shell_path == shell_path)
                {
                    result.push(PortableDevice { name, shell_path });
                }
            }
            index += 1;
        }

        unsafe {
            SetupDiDestroyDeviceInfoList(devices);
        }
        result.sort_by(|left, right| left.name.cmp(&right.name));
        result
    }

    fn device_instance_id(info: &SP_DEVINFO_DATA) -> Option<String> {
        let mut buffer = [0u16; 512];
        let result =
            unsafe { CM_Get_Device_IDW(info.DevInst, buffer.as_mut_ptr(), buffer.len() as u32, 0) };
        (result == 0)
            .then(|| utf16_string(&buffer))
            .filter(|value| !value.is_empty())
    }

    fn portable_shell_path(instance_id: &str) -> String {
        const COMPUTER_CLSID: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\";
        const WPD_DEVICE_INTERFACE: &str = "{6ac27878-a6fa-4155-ba85-f98f491d4f33}";
        let escaped = instance_id.to_ascii_lowercase().replace('\\', "#");
        format!("{COMPUTER_CLSID}\\\\?\\{escaped}#{WPD_DEVICE_INTERFACE}")
    }

    fn device_registry_string(
        devices: isize,
        info: &SP_DEVINFO_DATA,
        property: u32,
    ) -> Option<String> {
        let mut buffer = [0u16; 512];
        let mut required = 0u32;
        let mut property_type = 0u32;
        let result = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                devices,
                info,
                property,
                &mut property_type,
                buffer.as_mut_ptr().cast::<u8>(),
                size_of_val(&buffer) as u32,
                &mut required,
            )
        };
        (result != 0)
            .then(|| utf16_string(&buffer))
            .filter(|name| !name.is_empty())
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn utf16_string(buffer: &[u16]) -> String {
        let length = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..length])
            .trim()
            .to_string()
    }

    #[cfg(test)]
    mod tests {
        use std::path::Path;

        use super::super::VolumeKind;
        use super::{
            DRIVE_FIXED, DRIVE_REMOVABLE, classify_volume, is_network_path, portable_shell_path,
            read_ascii,
        };
        use windows_sys::Win32::Storage::FileSystem::BusTypeUsb;

        #[test]
        fn classifies_usb_volumes_by_bus_type() {
            assert_eq!(
                classify_volume(DRIVE_FIXED, Some(BusTypeUsb)),
                VolumeKind::Usb
            );
            assert_eq!(
                classify_volume(DRIVE_REMOVABLE, Some(BusTypeUsb)),
                VolumeKind::Usb
            );
            assert_eq!(classify_volume(DRIVE_FIXED, None), VolumeKind::Fixed);
            assert_eq!(
                classify_volume(DRIVE_REMOVABLE, None),
                VolumeKind::Removable
            );
        }

        #[test]
        fn reads_null_terminated_storage_names() {
            let bytes = b"\0\0Kingston\0DataTraveler\0";
            assert_eq!(read_ascii(bytes, 2), Some("Kingston".to_string()));
            assert_eq!(read_ascii(bytes, 11), Some("DataTraveler".to_string()));
        }

        #[test]
        fn builds_the_wpd_shell_namespace_path() {
            assert_eq!(
                portable_shell_path(r"USB\VID_05AC&PID_12A8&MI_00\6&2E02EB0C&0&0000"),
                r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\\?\usb#vid_05ac&pid_12a8&mi_00#6&2e02eb0c&0&0000#{6ac27878-a6fa-4155-ba85-f98f491d4f33}"
            );
        }

        #[test]
        fn recognizes_unc_paths_as_network_locations() {
            assert!(is_network_path(Path::new(r"\\server\share\folder")));
            assert!(!is_network_path(Path::new(r"C:\Users")));
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{DeviceCache, DeviceSnapshot, StorageVolume, VolumeKind};
    use notify::{RecommendedWatcher, RecursiveMode, Watcher};
    use std::ffi::CStr;
    use std::mem::size_of;
    use std::path::Path;
    use sysinfo::Disks;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct DeviceIdentity(u128);

    pub struct DeviceWatcher {
        _watcher: RecommendedWatcher,
    }

    impl DeviceWatcher {
        pub fn new(cache: &'static DeviceCache) -> Result<Self, String> {
            let mut watcher =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    if let Ok(event) = event
                        && !matches!(event.kind, notify::EventKind::Access(_))
                    {
                        cache.signal_change();
                    }
                })
                .map_err(|error| format!("recommended watcher: {error}"))?;
            watcher
                .watch(Path::new("/Volumes"), RecursiveMode::NonRecursive)
                .map_err(|error| format!("watch /Volumes: {error}"))?;
            Ok(Self { _watcher: watcher })
        }
    }

    pub fn snapshot_identity() -> DeviceIdentity {
        let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
        if count <= 0 {
            return DeviceIdentity(0);
        }
        let capacity = count as usize;
        let byte_len = capacity.saturating_mul(size_of::<libc::statfs>());
        let Ok(byte_len) = i32::try_from(byte_len) else {
            return DeviceIdentity(0);
        };
        let mut filesystems = Vec::<libc::statfs>::with_capacity(capacity);
        let count =
            unsafe { libc::getfsstat(filesystems.as_mut_ptr(), byte_len, libc::MNT_NOWAIT) };
        if count <= 0 {
            return DeviceIdentity(0);
        }
        unsafe {
            filesystems.set_len(count as usize);
        }

        let mut first = 0xcbf2_9ce4_8422_2325u64;
        let mut second = 0x9e37_79b9_7f4a_7c15u64;
        mix(&mut first, &(count as u64).to_le_bytes());
        mix(&mut second, &(count as u64).to_le_bytes());
        for filesystem in &filesystems {
            let mount = unsafe { CStr::from_ptr(filesystem.f_mntonname.as_ptr()) }.to_bytes();
            let kind = unsafe { CStr::from_ptr(filesystem.f_fstypename.as_ptr()) }.to_bytes();
            mix(&mut first, mount);
            mix(&mut first, kind);
            mix(&mut first, &filesystem.f_flags.to_le_bytes());
            mix(&mut second, kind);
            mix(&mut second, mount);
            mix(&mut second, &filesystem.f_flags.to_le_bytes());
        }
        DeviceIdentity((first as u128) | ((second as u128) << 64))
    }

    fn mix(hash: &mut u64, bytes: &[u8]) {
        *hash ^= bytes.len() as u64;
        *hash = hash.wrapping_mul(0x100_0000_01b3);
        for byte in bytes {
            *hash ^= *byte as u64;
            *hash = hash.wrapping_mul(0x100_0000_01b3);
        }
    }

    pub fn snapshot() -> DeviceSnapshot {
        let disks = Disks::new_with_refreshed_list();
        let mut volumes = disks
            .list()
            .iter()
            .filter(|disk| !disk.mount_point().starts_with("/System/Volumes/"))
            .map(|disk| {
                let mount = disk.mount_point();
                let file_system = disk.file_system().to_string_lossy().to_lowercase();
                let kind = if matches!(file_system.as_str(), "smbfs" | "nfs" | "afpfs") {
                    VolumeKind::Network
                } else if matches!(file_system.as_str(), "cd9660" | "udf") {
                    VolumeKind::Optical
                } else if disk.is_removable() || mount.starts_with("/Volumes/") {
                    VolumeKind::Removable
                } else {
                    VolumeKind::Fixed
                };
                let name = disk.name().to_string_lossy().trim().to_string();
                StorageVolume {
                    path: mount.to_path_buf(),
                    volume_name: (!name.is_empty()).then_some(name.clone()),
                    device_name: (!name.is_empty()).then_some(name),
                    kind,
                    free_bytes: Some(disk.available_space()),
                    total_bytes: Some(disk.total_space()),
                }
            })
            .collect::<Vec<_>>();
        volumes.sort_by(|left, right| left.path.cmp(&right.path));
        DeviceSnapshot {
            volumes,
            portable_devices: Vec::new(),
        }
    }

    pub fn is_network_path(path: &Path) -> bool {
        Disks::new_with_refreshed_list().list().iter().any(|disk| {
            let file_system = disk.file_system().to_string_lossy().to_lowercase();
            matches!(file_system.as_str(), "smbfs" | "nfs" | "afpfs")
                && path.starts_with(disk.mount_point())
        })
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod platform {
    use super::{DeviceCache, DeviceSnapshot};
    use std::path::Path;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct DeviceIdentity;

    pub struct DeviceWatcher;

    impl DeviceWatcher {
        pub fn new(_cache: &'static DeviceCache) -> Result<Self, String> {
            Err("device notifications are not implemented on this platform".to_string())
        }
    }

    pub fn snapshot() -> DeviceSnapshot {
        DeviceSnapshot {
            volumes: Vec::new(),
            portable_devices: Vec::new(),
        }
    }

    pub fn snapshot_identity() -> DeviceIdentity {
        DeviceIdentity
    }

    pub fn is_network_path(_path: &Path) -> bool {
        false
    }
}

pub fn snapshot() -> DeviceSnapshot {
    let cache = device_cache();
    cache.ensure_started();
    let identity = platform::snapshot_identity();
    if let Some(snapshot) = cache.current_snapshot(identity) {
        return snapshot.as_ref().clone();
    }
    cache.refresh(false).as_ref().clone()
}

pub fn is_network_path(path: &std::path::Path) -> bool {
    platform::is_network_path(path)
}

#[cfg(test)]
mod tests {
    use super::{StorageVolume, VolumeKind, is_portable_device_instance_id, portable_device_key};
    use std::path::PathBuf;

    fn volume(free_bytes: Option<u64>, total_bytes: Option<u64>) -> StorageVolume {
        StorageVolume {
            path: PathBuf::from("/"),
            volume_name: Some("System".to_string()),
            device_name: None,
            kind: VolumeKind::Fixed,
            free_bytes,
            total_bytes,
        }
    }

    #[test]
    fn formats_volume_capacity_as_free_and_total_space() {
        let detail = volume(
            Some(300 * 1024 * 1024 * 1024),
            Some(512 * 1024 * 1024 * 1024),
        )
        .capacity_label();

        assert_eq!(detail.as_deref(), Some("300.0 GB 可用 / 512.0 GB"));
    }

    #[test]
    fn volume_capacity_requires_free_and_total_space() {
        assert_eq!(volume(Some(300), None).capacity_label(), None);
        assert_eq!(volume(None, Some(512)).capacity_label(), None);
    }

    #[test]
    fn portable_device_keys_are_readable_and_distinct() {
        let first = portable_device_key("Pixel 7", r"\\?\usb#vid_18d1&pid_4ee1#ABC#{6ac27878}");
        let second = portable_device_key("Pixel 7", r"\\?\usb#vid_18d1&pid_4ee1#XYZ#{6ac27878}");
        assert!(first.starts_with("pixel-7-"));
        assert_ne!(first, second);
        assert_eq!(
            first,
            portable_device_key("Pixel 7", r"\\?\USB#VID_18D1&PID_4EE1#abc#{6AC27878}",)
        );
        assert!(portable_device_key("手机", "x").starts_with("device-"));
    }

    #[test]
    fn mass_storage_wpd_duplicates_are_filtered() {
        assert!(!is_portable_device_instance_id(
            r"\\?\SWD#WPDBUSENUMROOT#UMB#2&37C186B&0&STORAGE#VOLUME"
        ));
        assert!(is_portable_device_instance_id(
            r"\\?\USB#VID_18D1&PID_4EE1#0a1b2c#{6ac27878}"
        ));
    }

    #[test]
    fn device_identity_is_stable_without_mount_changes() {
        let first = super::platform::snapshot_identity();
        let second = super::platform::snapshot_identity();
        assert_eq!(first, second);
    }

    #[test]
    #[ignore = "focused volume enumeration cache measurement"]
    fn volume_enumeration_cache_latency() {
        let cold_started = std::time::Instant::now();
        let cold = super::snapshot();
        let cold_elapsed = cold_started.elapsed();
        assert!(
            !cold.volumes.is_empty() || cfg!(not(any(target_os = "windows", target_os = "macos")))
        );

        let mut samples = Vec::with_capacity(2_000);
        for _ in 0..2_000 {
            let started = std::time::Instant::now();
            let snapshot = std::hint::black_box(super::snapshot());
            samples.push(started.elapsed());
            std::hint::black_box(snapshot);
        }
        samples.sort_unstable();
        let p50 = samples[samples.len() / 2];
        let p95 = samples[(samples.len() * 95 / 100).min(samples.len() - 1)];
        println!(
            "volume_enumeration cold={:.3}ms p50={:.3}ms p95={:.3}ms samples={}",
            cold_elapsed.as_secs_f64() * 1_000.0,
            p50.as_secs_f64() * 1_000.0,
            p95.as_secs_f64() * 1_000.0,
            samples.len()
        );
    }
}
