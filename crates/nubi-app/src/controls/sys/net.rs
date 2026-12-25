//! Wi-Fi networks and Bluetooth devices: what the tiles are called, and the lists under them.
use std::collections::BTreeMap;
use windows::core::{GUID, PCWSTR};
use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
use windows::Win32::Devices::Bluetooth::{BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindNextDevice, BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_ID_ListW, CM_Get_Device_ID_List_SizeW, CM_Locate_DevNodeW, CM_GETIDLIST_FILTER_ENUMERATOR,
    CM_GETIDLIST_FILTER_PRESENT, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
};
use windows::Win32::Devices::Properties::DEVPROPTYPE;
use windows::Win32::Foundation::{DEVPROPKEY, ERROR_ACCESS_DENIED, HANDLE, TRUE};
use windows::Win32::NetworkManagement::WiFi::{
    dot11_BSS_type_any, wlan_connection_mode_profile, WlanCloseHandle, WlanConnect, WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList, WlanOpenHandle, WlanScan,
    WLAN_AVAILABLE_NETWORK, WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_HAS_PROFILE, WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_PARAMETERS,
    WLAN_INTERFACE_INFO, WLAN_INTERFACE_INFO_LIST,
};

/// One line of a list. `saved`: Windows knows the password, so a click can join.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub on: bool,
    pub saved: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct List {
    pub kind: &'static str,
    pub items: Vec<Choice>,
    /// Said in place of an empty list.
    pub note: &'static str,
}

/// Longer lists end in a link to Windows, which has room for them.
const MOST: usize = 6;

struct Client(HANDLE);
impl Client {
    fn open() -> Option<Self> {
        let (mut version, mut client) = (0, HANDLE::default());
        (unsafe { WlanOpenHandle(2, None, &mut version, &mut client) } == 0).then_some(Self(client))
    }
    fn cards(&self) -> Vec<GUID> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        if unsafe { WlanEnumInterfaces(self.0, None, &mut list) } != 0 || list.is_null() {
            return Vec::new();
        }
        // SAFETY: Windows returned `dwNumberOfItems` entries behind the header; they are copied before the memory is freed.
        unsafe {
            let first = std::ptr::addr_of!((*list).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>();
            let cards = (0..(*list).dwNumberOfItems as usize).map(|index| (*first.add(index)).InterfaceGuid).collect();
            WlanFreeMemory(list.cast());
            cards
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.0, None) };
    }
}

/// The connected network by the name Windows keeps for it. Unlike the list of networks in range,
/// this needs no location permission.
pub fn wifi() -> Option<String> {
    NetworkInformation::GetConnectionProfiles().ok()?.into_iter().find_map(|profile| {
        (profile.IsWlanConnectionProfile().ok()? && profile.GetNetworkConnectivityLevel().ok()? != NetworkConnectivityLevel::None)
            .then(|| profile.ProfileName().ok().map(|name| name.to_string()).filter(|name| !name.is_empty()))
            .flatten()
    })
}

/// Asks Windows to look for networks again. The answer shows in a later read of the list.
pub fn scan() {
    let Some(client) = Client::open() else { return };
    for card in client.cards() {
        unsafe { WlanScan(client.0, &card, None, None, None) };
    }
}

pub fn join(profile: &str) -> bool {
    let Some(client) = Client::open() else { return false };
    let wide: Vec<u16> = profile.encode_utf16().chain(Some(0)).collect();
    let how = WLAN_CONNECTION_PARAMETERS { wlanConnectionMode: wlan_connection_mode_profile, strProfile: PCWSTR(wide.as_ptr()), dot11BssType: dot11_BSS_type_any, ..Default::default() };
    client.cards().iter().any(|card| unsafe { WlanConnect(client.0, card, &how, None) } == 0)
}

fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(&wide[..wide.iter().position(|&unit| unit == 0).unwrap_or(wide.len())])
}

/// Networks in range: the connected one, then saved ones, then the strongest.
pub fn networks() -> List {
    let mut list = List { kind: "wifi", ..Default::default() };
    let mut found: Vec<(Choice, u32)> = Vec::new();
    let mut denied = false;
    if let Some(client) = Client::open() {
        for card in client.cards() {
            let mut networks: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
            let result = unsafe { WlanGetAvailableNetworkList(client.0, &card, 0, None, &mut networks) };
            denied |= result == ERROR_ACCESS_DENIED.0;
            if result != 0 || networks.is_null() {
                continue;
            }
            // SAFETY: as in `cards`.
            let copied: Vec<WLAN_AVAILABLE_NETWORK> = unsafe {
                let first = std::ptr::addr_of!((*networks).Network).cast::<WLAN_AVAILABLE_NETWORK>();
                let copied = (0..(*networks).dwNumberOfItems as usize).map(|index| *first.add(index)).collect();
                WlanFreeMemory(networks.cast());
                copied
            };
            for network in copied {
                let length = (network.dot11Ssid.uSSIDLength as usize).min(network.dot11Ssid.ucSSID.len());
                let name = String::from_utf8_lossy(&network.dot11Ssid.ucSSID[..length]).into_owned();
                if name.is_empty() {
                    continue;
                }
                let on = network.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0;
                let saved = network.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0;
                let detail = if on { "Connected" } else if saved { "Saved" } else if network.bSecurityEnabled.as_bool() { "Needs a password" } else { "Open" };
                let choice = Choice { id: if saved { text(&network.strProfileName) } else { name.clone() }, name, detail: detail.into(), on, saved };
                // Windows lists a saved network twice: with and without its profile.
                match found.iter_mut().find(|(old, _)| old.name == choice.name) {
                    Some(old) if (on, saved) > (old.0.on, old.0.saved) => *old = (choice, network.wlanSignalQuality),
                    Some(_) => {}
                    None => found.push((choice, network.wlanSignalQuality)),
                }
            }
        }
    }
    found.sort_by_key(|(choice, signal)| (!choice.on, !choice.saved, std::cmp::Reverse(*signal)));
    list.items = found.into_iter().map(|(choice, _)| choice).take(MOST).collect();
    list.note = if denied { "Windows hides the networks. Turn on location for desktop apps to see them" } else { "No networks in range" };
    list
}

/// What Windows knows about a paired device.
#[derive(Default)]
struct Paired {
    name: String,
    connected: bool,
    battery: Option<u8>,
}

/// Paired devices by address: classic ones from the Bluetooth list, low energy ones (most mice and
/// keyboards) from the device tree, which also holds the batteries. No inquiry, so it is quick.
fn paired() -> BTreeMap<String, Paired> {
    let mut devices: BTreeMap<String, Paired> = BTreeMap::new();
    let params = BLUETOOTH_DEVICE_SEARCH_PARAMS { dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32, fReturnAuthenticated: TRUE, fReturnRemembered: TRUE, fReturnConnected: TRUE, ..Default::default() };
    let mut info = BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
    if let Ok(find) = unsafe { BluetoothFindFirstDevice(&params, &mut info) } {
        loop {
            // SAFETY: both forms of the address are plain bytes.
            let address = format!("{:012X}", unsafe { info.Address.Anonymous.ullLong } & 0xFFFF_FFFF_FFFF);
            devices.insert(address, Paired { name: text(&info.szName), connected: info.fConnected.as_bool(), battery: None });
            if unsafe { BluetoothFindNextDevice(find, &mut info) }.is_err() {
                break;
            }
        }
        let _ = unsafe { BluetoothFindDeviceClose(find) };
    }
    for bus in ["BTHENUM", "BTHLE"] {
        for id in nodes(bus) {
            let Some(address) = address(&id) else { continue };
            let mut node = 0;
            let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
            if unsafe { CM_Locate_DevNodeW(&mut node, PCWSTR(wide.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) } != CR_SUCCESS {
                continue;
            }
            // The device itself, not one of its services.
            if id.to_uppercase().starts_with("BTHLE\\DEV_") && !devices.contains_key(&address) {
                let name = property(node, &NAME).map(|bytes| text(&bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<_>>())).unwrap_or_default();
                let connected = property(node, &CONNECTED).is_some_and(|bytes| bytes.first().is_some_and(|byte| *byte != 0));
                devices.insert(address.clone(), Paired { name, connected, battery: None });
            }
            if let (Some(device), Some(&[level])) = (devices.get_mut(&address), property(node, &BATTERY).as_deref()) {
                device.battery = Some(level.min(100));
            }
        }
    }
    devices.retain(|_, device| !device.name.is_empty());
    devices
}

/// DEVPKEY_NAME, DEVPKEY_Device's "is connected", and the battery level headsets, mice and keyboards report.
const NAME: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac), pid: 10 };
const CONNECTED: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29), pid: 15 };
const BATTERY: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5), pid: 2 };

fn property(node: u32, key: &DEVPROPKEY) -> Option<Vec<u8>> {
    let (mut kind, mut buffer) = (DEVPROPTYPE::default(), [0u8; 512]);
    let mut size = buffer.len() as u32;
    let result = unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, Some(buffer.as_mut_ptr()), &mut size, 0) };
    (result == CR_SUCCESS).then(|| buffer[..size as usize].to_vec())
}

/// Device ids under one bus, in the ids' own spelling.
fn nodes(bus: &str) -> Vec<String> {
    let wide: Vec<u16> = bus.encode_utf16().chain(Some(0)).collect();
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    let mut length = 0;
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut length, PCWSTR(wide.as_ptr()), flags) } != CR_SUCCESS || length == 0 {
        return Vec::new();
    }
    let mut buffer = vec![0u16; length as usize];
    if unsafe { CM_Get_Device_ID_ListW(PCWSTR(wide.as_ptr()), &mut buffer, flags) } != CR_SUCCESS {
        return Vec::new();
    }
    buffer.split(|&unit| unit == 0).filter(|id| !id.is_empty()).map(String::from_utf16_lossy).collect()
}

/// The twelve hex digits in "BTHLE\DEV_AABBCCDDEEFF\..." and "BTHENUM\{0000111E-...}\7&1&0&AABBCCDDEEFF_C00000000".
fn address(id: &str) -> Option<String> {
    let id = id.to_uppercase();
    id.split(|sign: char| !sign.is_ascii_alphanumeric())
        .rfind(|part| part.len() == 12 && *part != "000000000000" && part.chars().all(|sign| sign.is_ascii_hexdigit()) && !id.contains(&format!("-{part}}}")))
        .map(Into::into)
}

/// Name of the first connected Bluetooth device, and how many more there are.
pub fn bluetooth() -> Option<String> {
    let mut names = paired().into_values().filter(|device| device.connected).map(|device| device.name);
    let first = names.next()?;
    Some(match names.count() {
        0 => first,
        more => format!("{first} +{more}"),
    })
}

pub fn devices() -> List {
    let mut items: Vec<Choice> = paired()
        .into_iter()
        .map(|(id, device)| Choice {
            detail: match (device.connected, device.battery) {
                (true, Some(level)) => format!("{level}% battery"),
                (true, None) => "Connected".into(),
                (false, _) => "Not connected".into(),
            },
            id,
            name: device.name,
            on: device.connected,
            saved: true,
        })
        .collect();
    items.sort_by_key(|item| (!item.on, item.name.to_lowercase()));
    items.truncate(MOST);
    List { kind: "bt", items, note: "No devices are paired" }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_device_id_holds_its_address() {
        for (id, address) in [
            ("BTHLE\\DEV_D4A1B2C3D4E5\\7&2F8E&0&D4A1B2C3D4E5", Some("D4A1B2C3D4E5")),
            ("BTHENUM\\{0000111E-0000-1000-8000-00805F9B34FB}_VID&0001054C_PID&0CD3\\7&1A&0&AABBCCDDEEFF_C00000000", Some("AABBCCDDEEFF")),
            ("BTHENUM\\{0000111E-0000-1000-8000-00805F9B34FB}_LOCALMFG&0002\\7&1A&0&000000000000_00000000", None),
        ] {
            assert_eq!(super::address(id).as_deref(), address, "{id}");
        }
    }
}
