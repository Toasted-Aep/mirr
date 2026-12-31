//! Does the Windows firewall let phones through to Mirr and UxPlay? It only
//! looks. Changing the rules is up to the user, in Windows' own page.

use std::path::PathBuf;

/// What one incoming rule for a program says.
#[derive(Clone, Copy, Debug)]
struct Rule {
    allow: bool,
    /// The kinds of network it is for, as bits: 1 work, 2 private, 4 public.
    networks: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Open,
    Blocked,
    /// No rule at all: Windows asks the user as soon as the program listens.
    Unasked,
}

/// What the program's rules mean on this kind of network.
fn verdict(rules: &[Rule], network: i32) -> Verdict {
    let mut here = rules.iter().filter(|r| r.networks & network != 0).peekable();
    if rules.is_empty() {
        Verdict::Unasked
    } else if here.peek().is_none() || here.any(|r| !r.allow) {
        // Windows asks only once: allowed on another kind of network is blocked on this one
        Verdict::Blocked
    } else {
        Verdict::Open
    }
}

fn network_name(network: i32) -> &'static str {
    match network {
        1 => "Domain",
        2 => "Private",
        _ => "Public",
    }
}

/// { blocked: [name], unasked: [name], network: "Private" | "Public" | "Domain" }.
/// Both lists are empty when all is well, or when it can't be found out.
pub fn state(programs: Vec<(&'static str, PathBuf)>) -> serde_json::Value {
    #[cfg(windows)]
    let (network, verdicts) = {
        let _com = crate::audio::ComGuard::new();
        rules::look(&programs).unwrap_or_else(|e| {
            eprintln!("[firewall] can't read the rules: {e}");
            (4, Vec::new())
        })
    };
    #[cfg(not(windows))]
    let (network, verdicts) = (4, Vec::<Verdict>::new());
    let which = |wanted: Verdict| -> Vec<&str> {
        programs.iter().zip(&verdicts).filter(|(_, v)| **v == wanted).map(|((name, _), _)| *name).collect()
    };
    serde_json::json!({
        "blocked": which(Verdict::Blocked),
        "unasked": which(Verdict::Unasked),
        "network": network_name(network),
    })
}

/// Windows' page with the list of allowed programs.
pub fn open_settings() -> std::io::Result<()> {
    std::process::Command::new("control.exe")
        .args(["/name", "Microsoft.WindowsFirewall", "/page", "pageConfigureApps"])
        .spawn()
        .map(|_| ())
}

#[cfg(windows)]
mod rules {
    use super::{verdict, Rule, Verdict};
    use std::path::{Path, PathBuf};
    use windows::core::{Interface, Result, BSTR, HSTRING};
    use windows::Win32::NetworkManagement::WindowsFirewall::{
        INetFwPolicy2, INetFwRule, NetFwPolicy2, NET_FW_ACTION_ALLOW, NET_FW_PROFILE_TYPE2, NET_FW_RULE_DIR_IN,
    };
    use windows::Win32::Networking::NetworkListManager::{
        INetworkListManager, NetworkListManager, NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED, NLM_NETWORK_CATEGORY_PRIVATE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, IDispatch, CLSCTX_ALL};
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows::Win32::System::Ole::IEnumVARIANT;
    use windows::Win32::System::Variant::VARIANT;

    const TCP: i32 = 6;
    const ANY: i32 = 256;

    /// Rules name programs as `%ProgramFiles%\...` or in full, in any case.
    fn same_file(rule: &BSTR, exe: &Path) -> bool {
        let mut full = [0u16; 1024];
        let len = unsafe { ExpandEnvironmentStringsW(&HSTRING::from(rule.to_string()), Some(&mut full)) } as usize;
        let rule = if (1..=full.len()).contains(&len) { String::from_utf16_lossy(&full[..len - 1]) } else { rule.to_string() };
        rule.replace('/', "\\").to_lowercase() == exe.to_string_lossy().replace('/', "\\").to_lowercase()
    }

    /// The kind of the network that phones come in from. A PC can be in several:
    /// a virtual machine's network usually counts as public and says nothing.
    fn main_network() -> Result<Option<i32>> {
        let Some(wanted) = crate::network::main_adapter() else { return Ok(None) };
        let list: INetworkListManager = unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)? };
        let connections = unsafe { list.GetNetworkConnections()? };
        loop {
            let mut one = [None];
            let mut got = 0;
            unsafe { connections.Next(&mut one, Some(&mut got))? };
            let Some(connection) = one[0].take().filter(|_| got == 1) else { return Ok(None) };
            let id = format!("{{{:?}}}", unsafe { connection.GetAdapterId()? });
            if id.eq_ignore_ascii_case(&wanted) {
                return Ok(Some(match unsafe { connection.GetNetwork()?.GetCategory()? } {
                    NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED => 1,
                    NLM_NETWORK_CATEGORY_PRIVATE => 2,
                    _ => 4,
                }));
            }
        }
    }

    /// The kind of network, and what the firewall does with each program there.
    pub fn look(programs: &[(&'static str, PathBuf)]) -> Result<(i32, Vec<Verdict>)> {
        let policy: INetFwPolicy2 = unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_ALL)? };
        let network = match main_network() {
            Ok(Some(network)) => network,
            // No network: nothing to say about it.
            _ => return Ok((4, vec![Verdict::Open; programs.len()])),
        };
        let profile = NET_FW_PROFILE_TYPE2(network);
        if !unsafe { policy.get_FirewallEnabled(profile)? }.as_bool() {
            return Ok((network, vec![Verdict::Open; programs.len()]));
        }
        if unsafe { policy.get_BlockAllInboundTraffic(profile)? }.as_bool() {
            return Ok((network, vec![Verdict::Blocked; programs.len()]));
        }
        let mut found: Vec<Vec<Rule>> = vec![Vec::new(); programs.len()];
        let all: IEnumVARIANT = unsafe { policy.Rules()?._NewEnum()? }.cast()?;
        loop {
            let mut one = [VARIANT::default()];
            let mut got = 0;
            if unsafe { all.Next(&mut one, &mut got) }.is_err() || got == 0 {
                break;
            }
            let Ok(rule) = IDispatch::try_from(&one[0]).and_then(|d| d.cast::<INetFwRule>()) else { continue };
            unsafe {
                let Ok(program) = rule.ApplicationName() else { continue };
                if program.is_empty() || !rule.Enabled()?.as_bool() || rule.Direction()? != NET_FW_RULE_DIR_IN {
                    continue;
                }
                if !matches!(rule.Protocol()?, TCP | ANY) {
                    continue;
                }
                for (i, (_, exe)) in programs.iter().enumerate() {
                    if same_file(&program, exe) {
                        found[i].push(Rule { allow: rule.Action()? == NET_FW_ACTION_ALLOW, networks: rule.Profiles()? });
                    }
                }
            }
        }
        Ok((network, found.iter().map(|rules| verdict(rules, network)).collect()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn finds_the_program_a_rule_is_for() {
            let exe = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32").join("svchost.exe");
            assert!(same_file(&BSTR::from(r"%SystemRoot%\system32\SVCHOST.EXE"), &exe));
            assert!(same_file(&BSTR::from(exe.to_string_lossy().as_ref()), &exe));
            assert!(!same_file(&BSTR::from("System"), &exe));
        }

        #[test]
        fn reads_the_real_rules() {
            let _com = crate::audio::ComGuard::new();
            let nobody = PathBuf::from(r"C:\nowhere\nobody.exe");
            let (network, verdicts) = look(&[("Nobody", nobody)]).expect("any user may read the rules");
            assert!([1, 2, 4].contains(&network));
            assert_eq!(verdicts.len(), 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRIVATE: i32 = 2;
    const PUBLIC: i32 = 4;
    const EVERYWHERE: i32 = i32::MAX;

    #[test]
    fn what_the_rules_mean() {
        let allow = |networks| Rule { allow: true, networks };
        let block = |networks| Rule { allow: false, networks };
        assert_eq!(verdict(&[], PUBLIC), Verdict::Unasked);
        assert_eq!(verdict(&[allow(PRIVATE)], PRIVATE), Verdict::Open);
        assert_eq!(verdict(&[allow(EVERYWHERE)], PUBLIC), Verdict::Open);
        // allowed at home, and now in a network that Windows calls public
        assert_eq!(verdict(&[allow(PRIVATE)], PUBLIC), Verdict::Blocked);
        // "Cancel" on Windows' question leaves a rule that blocks, and that one wins
        assert_eq!(verdict(&[block(PUBLIC)], PUBLIC), Verdict::Blocked);
        assert_eq!(verdict(&[allow(EVERYWHERE), block(PUBLIC)], PUBLIC), Verdict::Blocked);
        assert_eq!(verdict(&[allow(EVERYWHERE), block(PUBLIC)], PRIVATE), Verdict::Open);
    }
}
