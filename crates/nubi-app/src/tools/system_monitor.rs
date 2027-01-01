//! One-second snapshots, with a worker whose lifetime is exactly the visible monitor pane.
use std::{
    collections::BTreeMap,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::FILETIME,
        NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
        Storage::FileSystem::*,
        System::{SystemInformation::*, Threading::GetSystemTimes},
    },
};

/// One line of the pane; `percent` draws a bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub label: String,
    pub value: String,
    pub percent: Option<f64>,
    /// What a value is out of: "free of 953 GB".
    pub note: String,
}
fn reading(label: &str, value: impl Into<String>, percent: Option<f64>) -> Reading {
    Reading { label: label.into(), value: value.into(), percent, note: String::new() }
}

type Counters = BTreeMap<u64, (u64, u64)>;
fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}
pub fn cpu_sample() -> Result<(u64, u64), String> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }
        .map_err(|e| e.to_string())?;
    Ok((ticks(idle), ticks(kernel) + ticks(user)))
}
pub fn cpu_percent(old: (u64, u64), new: (u64, u64)) -> Option<f64> {
    let total = new.1.checked_sub(old.1)?;
    let idle = new.0.checked_sub(old.0)?;
    (total > 0).then(|| 100. * (1. - idle as f64 / total as f64).clamp(0., 1.))
}
/// In use and all, in bytes, and the share in use as Windows counts it.
pub fn memory_bytes() -> Result<(u64, u64, u32), String> {
    let mut state = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut state) }.map_err(|e| e.to_string())?;
    Ok((state.ullTotalPhys - state.ullAvailPhys, state.ullTotalPhys, state.dwMemoryLoad))
}
fn memory() -> Result<Reading, String> {
    let (used, all, load) = memory_bytes()?;
    let used = share(used as f64, all as f64);
    Ok(Reading { note: used.clone(), ..reading("Memory", used, Some(f64::from(load))) })
}
/// Free and all, in bytes, of the drive with Windows on it.
pub fn system_drive() -> Option<(u64, u64)> {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let path: Vec<u16> = format!("{drive}\\").encode_utf16().chain(Some(0)).collect();
    let (mut free, mut all) = (0, 0);
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), Some(&mut all), None) }.ok()?;
    Some((free, all))
}
fn network() -> Result<Counters, String> {
    unsafe {
        let mut pointer = std::ptr::null_mut();
        GetIfTable2(&mut pointer)
            .ok()
            .map_err(|error| error.to_string())?;
        struct Table(*mut MIB_IF_TABLE2);
        impl Drop for Table {
            fn drop(&mut self) {
                unsafe {
                    FreeMibTable(self.0.cast());
                }
            }
        }
        let table = Table(pointer);
        if table.0.is_null() {
            return Err("No network counters".into());
        }
        let rows = std::slice::from_raw_parts(
            std::ptr::addr_of!((*table.0).Table).cast::<MIB_IF_ROW2>(),
            (*table.0).NumEntries as usize,
        );
        let connected = rows.iter().filter(|row| {
            row.OperStatus == IfOperStatusUp && row.Type != IF_TYPE_SOFTWARE_LOOPBACK
        });
        // Prefer physical links so a VPN and its transport are not counted twice.
        let physical = connected
            .clone()
            .any(|row| row.InterfaceAndOperStatusFlags._bitfield & 1 != 0);
        Ok(connected
            .filter(|row| !physical || row.InterfaceAndOperStatusFlags._bitfield & 1 != 0)
            .map(|row| (row.InterfaceLuid.Value, (row.InOctets, row.OutOctets)))
            .collect())
    }
}
fn rates(old: &Counters, new: &Counters, seconds: f64) -> (f64, f64) {
    if seconds <= 0. {
        return (0., 0.);
    }
    let (mut down, mut up) = (0u64, 0u64);
    for (id, (rx, tx)) in new {
        if let Some((old_rx, old_tx)) = old.get(id) {
            down = down.saturating_add(rx.saturating_sub(*old_rx));
            up = up.saturating_add(tx.saturating_sub(*old_tx));
        }
    }
    (down as f64 / seconds, up as f64 / seconds)
}
fn drives() -> Vec<Reading> {
    unsafe {
        let size = GetLogicalDriveStringsW(None);
        if size == 0 {
            return vec![reading("Drives", "Unavailable", None)];
        }
        let mut buffer = vec![0u16; size as usize + 1];
        let count = GetLogicalDriveStringsW(Some(&mut buffer));
        if count == 0 || count as usize >= buffer.len() {
            return vec![reading("Drives", "Unavailable", None)];
        }
        buffer[..count as usize]
            .split(|c| *c == 0)
            .filter(|path| !path.is_empty())
            .map(|path| {
                let name = String::from_utf16_lossy(path);
                let wide: Vec<_> = path.iter().copied().chain(Some(0)).collect();
                let (mut free, mut total) = (0u64, 0u64);
                match GetDiskFreeSpaceExW(
                    PCWSTR(wide.as_ptr()),
                    Some(&mut free),
                    Some(&mut total),
                    None,
                ) {
                    Ok(()) => {
                        let full = (total > 0).then(|| 100. * total.saturating_sub(free) as f64 / total as f64);
                        // "391 GB" and "free of 953 GB".
                        let left = share(free as f64, total as f64);
                        let (part, rest) = left.split_once(" of ").unwrap_or((&left, ""));
                        let unit = rest.rsplit(' ').next().unwrap_or_default();
                        let name = name.trim_end_matches('\\');
                        Reading { note: format!("free of {rest}"), ..reading(name, format!("{part} {unit}"), full) }
                    }
                    Err(_) => reading(&name, "Unavailable", None),
                }
            })
            .collect()
    }
}
/// "8.1 of 16 GB": both in the unit of the total, in the units File Explorer shows.
fn share(part: f64, total: f64) -> String {
    let (mut scale, mut unit) = (1., "B");
    for next in ["KB", "MB", "GB", "TB"] {
        if total < scale * 1024. {
            break;
        }
        scale *= 1024.;
        unit = next;
    }
    let part = part / scale;
    let digits = usize::from(part < 100.);
    format!("{part:.digits$} of {:.0} {unit}", total / scale)
}
pub fn bytes(value: f64) -> String {
    let mut value = value;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1024. {
            break;
        }
        value /= 1024.;
        unit = next;
    }
    if unit == "B" {
        return format!("{value:.0} B");
    }
    let digits = usize::from(value < 10.);
    format!("{value:.digits$} {unit}")
}

pub struct Monitor {
    stop: mpsc::Sender<()>,
    thread: Option<thread::JoinHandle<()>>,
    pub updates: mpsc::Receiver<Vec<Reading>>,
}
impl Monitor {
    pub fn start(wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        let (stop, commands) = mpsc::channel();
        let (sender, updates) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("nubi-monitor".into())
            .spawn(move || {
                let mut previous_cpu = None;
                let mut previous_network: Option<(Instant, Counters)> = None;
                loop {
                    let start = Instant::now();
                    let cpu = match cpu_sample() {
                        Ok(sample) => {
                            let percent = previous_cpu.and_then(|old| cpu_percent(old, sample));
                            previous_cpu = Some(sample);
                            percent.map_or_else(
                                || reading("CPU", "Measuring…", None),
                                |percent| reading("CPU", format!("{percent:.0}%"), Some(percent)),
                            )
                        }
                        Err(_) => reading("CPU", "Unavailable", None),
                    };
                    let memory = memory().unwrap_or_else(|_| reading("Memory", "Unavailable", None));
                    let network = match network() {
                        Ok(sample) => {
                            let at = Instant::now();
                            let text = previous_network.as_ref().map_or_else(
                                || reading("Network", "Measuring…", None),
                                |(before, old)| {
                                    let (down, up) = rates(
                                        old,
                                        &sample,
                                        at.duration_since(*before).as_secs_f64(),
                                    );
                                    reading("Network", format!("{}/s down\n{}/s up", bytes(down), bytes(up)), None)
                                },
                            );
                            previous_network = Some((at, sample));
                            text
                        }
                        Err(_) => reading("Network", "Unavailable", None),
                    };
                    let mut lines = vec![cpu, memory, network];
                    lines.extend(drives());
                    if sender.send(lines).is_err() {
                        break;
                    }
                    wake();
                    match commands
                        .recv_timeout(Duration::from_secs(1).saturating_sub(start.elapsed()))
                    {
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        _ => break,
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            stop,
            thread: Some(thread),
            updates,
        })
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_share_uses_the_unit_of_the_total() {
        let gib = 1024f64.powi(3);
        assert_eq!(share(8.14 * gib, 15.8 * gib), "8.1 of 16 GB");
        assert_eq!(share(414.6 * gib, 952.7 * gib), "415 of 953 GB");
        assert_eq!(share(0.5 * gib, 2048. * gib), "0.0 of 2 TB");
        assert_eq!(share(0., 0.), "0.0 of 0 B");
    }
    #[test]
    fn counter_deltas_handle_adapter_changes_and_resets() {
        assert_eq!(cpu_percent((100, 200), (125, 300)), Some(75.));
        assert_eq!(cpu_percent((100, 200), (100, 200)), None);
        let old = BTreeMap::from([(1, (100, 200)), (2, (800, 900))]);
        let new = BTreeMap::from([(1, (140, 260)), (2, (1, 1)), (3, (10000, 20000))]);
        assert_eq!(rates(&old, &new, 2.), (20., 30.));
        assert_eq!(rates(&old, &new, 0.), (0., 0.));
    }
}
