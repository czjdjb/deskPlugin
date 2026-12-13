//! Read OS-reported Bluetooth batteries without opening a radio/GATT connection.
use std::collections::BTreeMap;
use windows::core::{Interface, HSTRING};
use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows::Foundation::{Collections::IIterable, IPropertyValue};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

const BATTERY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";
#[derive(Clone, serde::Serialize)]
struct Device { name: String, percent: Option<u8> }

fn props(keys: &[&str]) -> windows::core::Result<IIterable<HSTRING>> {
    keys.iter().map(|v| HSTRING::from(*v)).collect::<Vec<_>>().try_into()
}
fn value(device: &DeviceInformation, key: &str) -> Option<IPropertyValue> {
    device.Properties().ok()?.Lookup(&HSTRING::from(key)).ok()?.cast().ok()
}
fn container(device: &DeviceInformation) -> Option<String> {
    value(device, "System.Devices.ContainerId")?.GetGuid().ok().map(|id| format!("{id:?}"))
}
fn percentage(value: &IPropertyValue) -> Option<u8> {
    let number = value.GetUInt8().ok().map(u32::from)
        .or_else(|| value.GetUInt32().ok())
        .or_else(|| value.GetInt32().ok().and_then(|n| u32::try_from(n).ok()))?;
    u8::try_from(number).ok().filter(|n| *n <= 100)
}

fn snapshot() -> windows::core::Result<Vec<Device>> {
    // Device selectors include actual connection status; paired/present is not connected.
    let mut connected = BTreeMap::new();
    for selector in [
        BluetoothDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected)?,
        BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected)?,
    ] {
        let devices = DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(
            &selector, &props(&["System.Devices.ContainerId"])?)?.get()?;
        for device in devices {
            if let Some(id) = container(&device) {
                connected.entry(id).or_insert(Device {name: device.Name()?.to_string_lossy().trim().to_string(), percent: None});
            }
        }
    }
    if connected.is_empty() { return Ok(Vec::new()); }
    let nodes = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &HSTRING::from("System.Devices.DeviceInstanceId:~<\"BTH\""),
        &props(&["System.Devices.ContainerId", BATTERY])?, DeviceInformationKind::Device)?.get()?;
    for node in nodes {
        if let Some(device) = container(&node).and_then(|id| connected.get_mut(&id)) {
            if let Some(percent) = value(&node, BATTERY).as_ref().and_then(percentage) {
                device.percent = Some(device.percent.map_or(percent, |old| old.min(percent)));
            }
        }
    }
    let mut devices: Vec<_> = connected.into_values().collect();
    devices.sort_by(|a,b| a.name.cmp(&b.name));
    Ok(devices)
}

fn read() -> Result<Vec<Device>, String> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|e| e.to_string())?;
    let result = snapshot().map_err(|e| e.to_string());
    unsafe { RoUninitialize() };
    result
}
pub fn report() -> String {
    match read() {
        Ok(devices) => serde_json::to_string_pretty(&devices).unwrap(),
        Err(error) => serde_json::json!({"error": error}).to_string(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn battery_range_and_unknown_are_distinct() {
        use windows::Foundation::PropertyValue;
        assert_eq!(percentage(&PropertyValue::CreateUInt8(0).unwrap().cast().unwrap()), Some(0));
        assert_eq!(percentage(&PropertyValue::CreateUInt32(100).unwrap().cast().unwrap()), Some(100));
        assert_eq!(percentage(&PropertyValue::CreateUInt32(255).unwrap().cast().unwrap()), None);
        assert_eq!(percentage(&PropertyValue::CreateInt32(-1).unwrap().cast().unwrap()), None);
    }
}
