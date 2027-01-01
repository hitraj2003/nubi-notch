//! Lets a paired phone in through the Windows firewall, for devices of the same network only.
//! Reading the rules needs no rights. Changing them does: Nubi starts itself once more, and Windows asks the person.
use std::os::windows::process::CommandExt;
use windows::{
    core::{w, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, ERROR_MORE_DATA, ERROR_SUCCESS},
        System::{
            Registry::{RegCloseKey, RegEnumValueW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD},
            Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE},
        },
        UI::{
            Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
            WindowsAndMessaging::SW_HIDE,
        },
    },
};

/// The argument of the second start, which has the rights.
pub const ARGUMENT: &str = "--allow-wifi";
const POLICY: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy");
const RULES: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A phone on the same network gets through. Reads about a thousand rules: not on the UI thread.
/// True as well when the rules cannot be read: then there is nothing Nubi could help with.
pub fn open() -> bool {
    let Ok(exe) = std::env::current_exe() else { return true };
    all_off() || rules().is_none_or(|rules| lets_in(&rules, &exe.to_string_lossy()))
}

fn all_off() -> bool {
    [w!("DomainProfile"), w!("StandardProfile"), w!("PublicProfile")].into_iter().all(|profile| {
        let key = HSTRING::from(format!("{}\\{}", unsafe { POLICY.display() }, unsafe { profile.display() }));
        let (mut value, mut size) = (1u32, size_of::<u32>() as u32);
        let read = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &key, w!("EnableFirewall"), RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut size)) };
        read == ERROR_SUCCESS && value == 0
    })
}

fn rules() -> Option<Vec<String>> {
    let mut key = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, RULES, None, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return None;
    }
    let mut rules = Vec::new();
    // The longest name Windows allows, and more than any rule needs.
    let (mut name, mut data) = (vec![0u16; 16384], vec![0u8; 65536]);
    for index in 0.. {
        let (mut name_size, mut size) = (name.len() as u32, data.len() as u32);
        let read = unsafe { RegEnumValueW(key, index, Some(PWSTR(name.as_mut_ptr())), &mut name_size, None, None, Some(data.as_mut_ptr()), Some(&mut size)) };
        if read == ERROR_MORE_DATA {
            continue;
        }
        if read != ERROR_SUCCESS {
            break;
        }
        let text: Vec<u16> = data[..size as usize].chunks_exact(2).map(|two| u16::from_le_bytes([two[0], two[1]])).collect();
        rules.push(String::from_utf16_lossy(&text).trim_end_matches('\0').to_string());
    }
    _ = unsafe { RegCloseKey(key) };
    Some(rules)
}

/// A rule reads "v2.33|Action=Allow|Active=TRUE|Dir=In|Protocol=17|App=C:\...|Name=...|". What is not named is not limited.
fn lets_in(rules: &[String], exe: &str) -> bool {
    let mut allowed = false;
    for rule in rules {
        let field = |name: &str| rule.split('|').find_map(|part| part.split_once('=').filter(|(key, _)| *key == name).map(|(_, value)| value));
        let ours = field("App").is_some_and(|app| app.to_lowercase() == exe.to_lowercase());
        // 17 is UDP.
        if !ours || field("Active") != Some("TRUE") || field("Dir") != Some("In") || field("Protocol").is_some_and(|protocol| protocol != "17") {
            continue;
        }
        match field("Action") {
            // It wins over every rule that allows.
            Some("Block") => return false,
            // One for home networks only does not help on a network Windows calls public.
            Some("Allow") => allowed |= field("Profile").is_none() && field("LPort").is_none(),
            _ => {}
        }
    }
    allowed
}

/// Windows asks the person. Waits for the answer: not on the UI thread.
pub fn allow() -> Result<(), String> {
    let exe = HSTRING::from(std::env::current_exe().map_err(|error| error.to_string())?.as_os_str());
    let argument = HSTRING::from(ARGUMENT);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(argument.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(if error.code() == ERROR_CANCELLED.to_hresult() { "Nothing was changed. Press Allow again when you are ready.".into() } else { format!("Windows could not ask: {error}") });
    }
    let mut code = 1;
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        _ = GetExitCodeProcess(info.hProcess, &mut code);
        _ = CloseHandle(info.hProcess);
    }
    if code == 0 && open() { Ok(()) } else { Err("Windows did not let your phone in. A rule of your company may forbid it.".into()) }
}

/// The second start, with the rights. The exit code says whether the rule is there.
pub fn add_rule() -> i32 {
    let (Ok(exe), Some(windows)) = (std::env::current_exe(), std::env::var_os("SystemRoot")) else { return 1 };
    let netsh = std::path::Path::new(&windows).join("System32").join("netsh.exe");
    let run = |action: &[&str]| {
        let program = format!("program={}", exe.display());
        std::process::Command::new(&netsh).args(["advfirewall", "firewall"]).args(action).arg(program).creation_flags(CREATE_NO_WINDOW).status().is_ok_and(|status| status.success())
    };
    // Only the rules for this program. It fails when there are none, which is fine.
    run(&["delete", "rule", "name=all", "dir=in"]);
    i32::from(!run(&["add", "rule", "name=Nubi (phone on the same network)", "dir=in", "action=allow", "protocol=udp", "remoteip=localsubnet", "profile=any", "enable=yes"]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\Mira\AppData\Local\Nubi\nubi.exe";
    fn rule(parts: &str) -> String {
        format!(r"v2.33|{parts}|App=c:\users\mira\appdata\local\nubi\NUBI.EXE|Name=Nubi|")
    }

    #[test]
    fn only_a_rule_for_every_network_lets_the_phone_in() {
        let allow = rule("Action=Allow|Active=TRUE|Dir=In|Protocol=17|RA4=LocalSubnet|RA6=LocalSubnet");
        assert!(lets_in(std::slice::from_ref(&allow), EXE));
        assert!(!lets_in(&[], EXE));
        assert!(!lets_in(std::slice::from_ref(&allow), r"C:\Other\nubi.exe"));
        for wrong in [
            "Action=Allow|Active=FALSE|Dir=In|Protocol=17",
            "Action=Allow|Active=TRUE|Dir=Out|Protocol=17",
            "Action=Allow|Active=TRUE|Dir=In|Protocol=6",
            "Action=Allow|Active=TRUE|Dir=In|Protocol=17|Profile=Private",
            "Action=Allow|Active=TRUE|Dir=In|Protocol=17|LPort=5000",
        ] {
            assert!(!lets_in(&[rule(wrong)], EXE), "{wrong}");
        }
        // Windows adds such a rule when somebody presses Cancel in its own question.
        for block in ["Action=Block|Active=TRUE|Dir=In|Protocol=17|Profile=Public", "Action=Block|Active=TRUE|Dir=In"] {
            assert!(!lets_in(&[allow.clone(), rule(block)], EXE), "{block}");
        }
        assert!(lets_in(&[allow, rule("Action=Block|Active=TRUE|Dir=In|Protocol=6")], EXE));
    }

    #[test]
    fn the_rules_of_this_pc_can_be_read() {
        let rules = rules().unwrap();
        assert!(rules.iter().any(|rule| rule.contains("Dir=In") && rule.contains("Action=Allow")), "{}", rules.len());
    }
}
