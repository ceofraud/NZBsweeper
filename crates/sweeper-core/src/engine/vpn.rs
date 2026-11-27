//! The VPN check: whether the connections to the news servers go through a VPN, and, with "only
//! through a VPN", the interface every connection is tied to.

use crate::network::{self, NetworkInterface};

use super::State;

/// What the status bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VpnState {
    /// Neither the check nor "only through a VPN" is on.
    #[default]
    Off,
    /// The first check has not finished yet.
    Checking,
    /// Every server is reached through a VPN, or connections are tied to one.
    Protected,
    /// At least one server is reached over an interface that is not a VPN.
    Exposed,
    /// Downloads wait: they may only go through a VPN, and it is not connected.
    Blocked,
    /// No server to check, or no server's address could be looked up.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VpnStatus {
    pub state: VpnState,
    /// One line: "Downloads go through wg0", "news.example.com does not go through a VPN", …
    pub summary: String,
    /// One line per server: where its connections go.
    pub details: Vec<String>,
}

/// A server as the check sees it.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub name: String,
    pub host: String,
    pub port: u16,
}

/// What one check found.
#[derive(Debug, Clone)]
pub(crate) struct VpnCheck {
    pub status: VpnStatus,
    /// With "only through a VPN": the interface to tie connections to, when it is connected.
    pub binding: Option<NetworkInterface>,
}

/// Looks at the interfaces and, without "only through a VPN", at the route to every server. Blocks:
/// it looks up the servers' addresses.
pub(crate) fn run(targets: &[Target], only: bool, wanted: &str) -> VpnCheck {
    let interfaces = network::interfaces();
    if only {
        return match network::choose(&interfaces, wanted) {
            Some(interface) => VpnCheck {
                status: VpnStatus {
                    state: VpnState::Protected,
                    summary: format!("Downloads only go through {}", interface.label()),
                    details: Vec::new(),
                },
                binding: Some(interface.clone()),
            },
            None => VpnCheck {
                status: VpnStatus {
                    state: VpnState::Blocked,
                    summary: if wanted.is_empty() {
                        "Kill switch: no VPN is connected, downloads wait until one is".into()
                    } else {
                        format!("Kill switch: {wanted} is not connected, downloads wait until it is")
                    },
                    details: Vec::new(),
                },
                binding: None,
            },
        };
    }
    if targets.is_empty() {
        let status = VpnStatus { state: VpnState::Unknown, summary: "No server to check".into(), details: Vec::new() };
        return VpnCheck { status, binding: None };
    }
    let mut protected = Vec::new();
    let mut exposed = Vec::new();
    let mut details = Vec::new();
    for target in targets {
        let route = network::resolve(&target.host, target.port).and_then(|addr| network::local_address_for(addr).map(|local| (addr, local)));
        match route {
            Ok((_, local)) => match network::owning(&interfaces, local) {
                Some(i) if i.is_vpn => {
                    details.push(format!("{}: through {}", target.name, i.label()));
                    // Each interface once, also when servers in between go through another.
                    if !protected.contains(&i.name) {
                        protected.push(i.name.clone());
                    }
                }
                Some(i) => {
                    details.push(format!("{}: through {}, not a VPN", target.name, i.label()));
                    exposed.push(target.name.clone());
                }
                None => {
                    details.push(format!("{}: from {local}, not a VPN", target.name));
                    exposed.push(target.name.clone());
                }
            },
            Err(e) => details.push(format!("{}: {e}", target.name)),
        }
    }
    let (state, summary) = if !exposed.is_empty() {
        let summary = if exposed.len() == targets.len() {
            "Downloads do not go through a VPN".to_string()
        } else {
            format!("{} does not go through a VPN", exposed.join(", "))
        };
        (VpnState::Exposed, summary)
    } else if !protected.is_empty() {
        (VpnState::Protected, format!("Downloads go through {}", protected.join(", ")))
    } else {
        (VpnState::Unknown, "Could not look up the servers".to_string())
    };
    VpnCheck { status: VpnStatus { state, summary, details }, binding: None }
}

impl State {
    /// "Only through a VPN" is on and no VPN to tie connections to is connected (or none was found yet).
    pub(crate) fn vpn_blocks_downloads(&self) -> bool {
        self.settings.vpn_only && self.vpn_binding.is_none()
    }

    /// The interface new connections must go through, or why none may be opened now.
    pub(crate) fn connection_route(&self) -> Result<Option<NetworkInterface>, String> {
        if !self.settings.vpn_only {
            return Ok(None);
        }
        self.vpn_binding.clone().map(Some).ok_or_else(|| {
            if self.vpn.summary.is_empty() { "Kill switch: waiting for the VPN".to_string() } else { self.vpn.summary.clone() }
        })
    }

    /// Starts a check off the engine thread unless one is running; one that is running when the settings
    /// changed is checked again when it ends.
    pub(crate) fn start_vpn_check(&mut self) {
        if !self.settings.watches_vpn() {
            self.reset_vpn();
            return;
        }
        if self.vpn_check_running {
            return;
        }
        let Some(core) = self.core() else { return };
        if self.vpn.state == VpnState::Off {
            self.vpn = VpnStatus { state: VpnState::Checking, summary: "Checking the network…".into(), details: Vec::new() };
        }
        self.vpn_check_running = true;
        let generation = self.vpn_generation;
        let targets: Vec<Target> = self
            .settings
            .servers
            .iter()
            .filter(|s| s.is_usable())
            .map(|s| Target { name: s.display_name().to_string(), host: s.host.clone(), port: u16::try_from(s.port).unwrap_or(0) })
            .collect();
        let (only, wanted) = (self.settings.vpn_only, self.settings.vpn_interface.clone());
        self.handle.spawn(async move {
            let check = tokio::task::spawn_blocking(move || run(&targets, only, &wanted)).await.ok();
            core.mutate(|st| st.take_vpn_check(generation, check));
        });
    }

    fn take_vpn_check(&mut self, generation: u64, check: Option<VpnCheck>) {
        self.vpn_check_running = false;
        if !self.settings.watches_vpn() {
            self.reset_vpn();
            return;
        }
        // The check itself failed (its task panicked): the next tick tries again, not a tight loop.
        let Some(check) = check else { return };
        // The settings changed while it ran: what it found may be about another interface.
        if generation != self.vpn_generation {
            self.start_vpn_check();
            return;
        }
        self.vpn = check.status;
        self.set_vpn_binding(check.binding);
    }

    /// Called when the VPN settings changed: checks again right away. With `reconnect` ("only through a
    /// VPN" or its interface changed) every connection starts over, and with "only through a VPN" none
    /// opens before the check found the interface.
    pub(crate) fn vpn_settings_changed(&mut self, reconnect: bool) {
        self.vpn_generation += 1;
        if reconnect {
            self.vpn_binding = None;
            self.stop_workers();
            self.restart_workers();
        }
        self.start_vpn_check();
    }

    fn reset_vpn(&mut self) {
        self.vpn = VpnStatus::default();
        self.set_vpn_binding(None);
    }

    /// Takes the interface new connections are tied to. Open connections start over when it is another
    /// interface, or when an address they may be bound to is gone, so none keeps going out a way the
    /// settings no longer allow. New addresses alone (IPv6 privacy addresses come and go) or the same
    /// addresses in another order leave them alone.
    fn set_vpn_binding(&mut self, binding: Option<NetworkInterface>) {
        if binding == self.vpn_binding {
            return;
        }
        let reconnect = binding_needs_reconnect(self.vpn_binding.as_ref(), binding.as_ref());
        let had_binding = self.vpn_binding.is_some();
        self.vpn_binding = binding;
        if reconnect && (had_binding || self.settings.vpn_only) {
            self.stop_workers();
            self.restart_workers();
        }
    }
}

/// Whether connections tied to `old` must start over now that `new` is the interface to use.
fn binding_needs_reconnect(old: Option<&NetworkInterface>, new: Option<&NetworkInterface>) -> bool {
    match (old, new) {
        (None, None) => false,
        (Some(old), Some(new)) => {
            old.name != new.name || old.index != new.index || old.addresses.iter().any(|a| !new.addresses.contains(a))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_servers_nothing_is_known() {
        let check = run(&[], false, "");
        assert_eq!(check.status.state, VpnState::Unknown);
        assert!(check.binding.is_none());
    }

    #[test]
    fn only_through_a_missing_interface_blocks() {
        let check = run(&[], true, "no-such-interface-0");
        assert_eq!(check.status.state, VpnState::Blocked);
        assert!(check.binding.is_none());
        assert!(check.status.summary.contains("no-such-interface-0"));
    }

    #[test]
    fn connections_start_over_only_when_the_interface_or_an_address_in_use_goes() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
        let v4 = IpAddr::V4(Ipv4Addr::new(10, 64, 0, 2));
        let v6 = |last| IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, last));
        let wg = |addresses: Vec<IpAddr>| NetworkInterface { name: "wg0".into(), description: String::new(), index: 7, addresses, is_vpn: true };
        let before = wg(vec![v4, v6(1)]);
        // Same addresses in another order, or one more: nothing changes for open connections.
        assert!(!binding_needs_reconnect(Some(&before), Some(&wg(vec![v6(1), v4]))));
        assert!(!binding_needs_reconnect(Some(&before), Some(&wg(vec![v4, v6(1), v6(2)]))));
        // An address gone, another interface, or none at all: they start over.
        assert!(binding_needs_reconnect(Some(&before), Some(&wg(vec![v4]))));
        assert!(binding_needs_reconnect(Some(&before), Some(&NetworkInterface { name: "utun3".into(), ..before.clone() })));
        assert!(binding_needs_reconnect(Some(&before), None));
        assert!(binding_needs_reconnect(None, Some(&before)));
        assert!(!binding_needs_reconnect(None, None));
    }

    #[test]
    fn a_server_on_the_loopback_is_not_behind_a_vpn() {
        let target = Target { name: "Local".into(), host: "127.0.0.1".into(), port: 119 };
        let check = run(&[target], false, "");
        // The loopback is no listed interface, so the route is reported as not a VPN.
        assert_eq!(check.status.state, VpnState::Exposed);
        assert_eq!(check.status.details.len(), 1);
    }
}
