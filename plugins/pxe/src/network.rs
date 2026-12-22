use std::{
    fs::{self, Permissions},
    net::{Ipv4Addr, SocketAddrV4},
    os::unix::fs::PermissionsExt,
    path::Path,
    time::Duration,
};

use anyhow::{bail, ensure, Context, Result};
use nix::{ifaddrs::getifaddrs, net::if_::InterfaceFlags};
use one_kvm_plugin_sdk::{embedded::EmbeddedProcess, runtime::Service};
use serde::Serialize;
use socket2::{Domain, Socket, Type};
use tokio::net::TcpListener;

use crate::Config;

const DNSMASQ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/dnsmasq"));
const BIOS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/undionly.kpxe"));
const SNP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/snponly.efi"));
const EFI: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ipxe.efi"));

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Interface {
    pub name: String,
    pub ip: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub id: String,
}

pub fn interfaces() -> Result<Vec<Interface>> {
    let mut list = Vec::new();
    for addr in getifaddrs()? {
        if !addr
            .flags
            .contains(InterfaceFlags::IFF_UP | InterfaceFlags::IFF_BROADCAST)
            || addr.flags.contains(InterfaceFlags::IFF_LOOPBACK)
        {
            continue;
        }
        let (Some(ip), Some(mask)) = (
            addr.address
                .and_then(|a| a.as_sockaddr_in().map(|s| s.ip())),
            addr.netmask
                .and_then(|a| a.as_sockaddr_in().map(|s| s.ip())),
        ) else {
            continue;
        };
        let name = addr.interface_name;
        // The name is interpolated into dnsmasq configuration; forbid wildcards,
        // separators and addresses on /31 or point-to-point links.
        let prefix = u32::from(mask).leading_ones();
        if !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            || !(1..=30).contains(&prefix)
            || u32::from(mask).count_ones() != prefix
        {
            continue;
        }
        list.push(Interface {
            id: format!("{name} {ip}/{prefix}"),
            name,
            ip,
            mask,
        });
    }
    list.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(list)
}

impl Interface {
    pub fn url(&self, port: u16) -> String {
        format!("http://{}:{port}", self.ip)
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        ip & self.mask == self.ip & self.mask
    }

    fn usable(&self, ip: Ipv4Addr) -> bool {
        self.contains(ip)
            && ip != self.ip
            && ip != self.ip & self.mask
            && ip != self.ip | !self.mask
    }

    fn dns_config(&self, cfg: &Config, local: &[Interface]) -> Result<String> {
        let name = &self.name;
        let ip = self.ip;
        let mask = self.mask;
        let mut text = format!("port=0\nno-hosts\nno-resolv\nbind-interfaces\ninterface={name}\nexcept-interface=lo\nenable-tftp={name}\ntftp-max=16\ndhcp-userclass=set:ipxe,iPXE\n");
        let efi = if cfg.efi == "ipxe.efi" {
            "ipxe.efi"
        } else {
            "snponly.efi"
        };
        match cfg.mode.as_str() {
            "proxy" => {
                text += &format!("dhcp-range={},proxy,{mask}\n", ip & mask);
                for (arch, file) in [(0, "undionly.kpxe"), (7, efi), (9, efi)] {
                    text += &format!("pxe-service=tag:!ipxe,{arch},One-KVM,{file},{ip}\npxe-service=tag:ipxe,{arch},One-KVM,boot.ipxe,{ip}\n");
                }
            }
            "server" => {
                let start = cfg
                    .pool_start
                    .parse::<Ipv4Addr>()
                    .context("Invalid DHCP pool start")?;
                let end = cfg
                    .pool_end
                    .parse::<Ipv4Addr>()
                    .context("Invalid DHCP pool end")?;
                let pool = start..=end;
                ensure!(
                    start <= end
                        && self.usable(start)
                        && self.usable(end)
                        && !local.iter().any(|i| pool.contains(&i.ip)),
                    "Check DHCP pool order, subnet and local address conflicts"
                );
                ensure!(
                    (2..=10080).contains(&cfg.lease_minutes),
                    "Invalid lease time"
                );
                // Firmware, iPXE and the installer can send different client IDs
                // for the same NIC. Keep a single lease throughout the boot.
                text += "dhcp-ignore-clid\n";
                text += &format!("dhcp-range={start},{end},{mask},{}m\n", cfg.lease_minutes);
                for (option, addr) in [("router", &cfg.gateway), ("dns-server", &cfg.dns)] {
                    text += &format!("dhcp-option=option:{option}");
                    if !addr.is_empty() {
                        let addr = addr
                            .parse::<Ipv4Addr>()
                            .with_context(|| format!("Invalid {option}"))?;
                        ensure!(
                            !pool.contains(&addr)
                                && !addr.is_unspecified()
                                && !addr.is_multicast()
                                && !addr.is_loopback()
                                && !addr.is_broadcast()
                                && (self.usable(addr)
                                    || (option == "dns-server" && !self.contains(addr))),
                            "Invalid or conflicting {option}"
                        );
                        text += &format!(",{addr}");
                    }
                    text += "\n";
                }
                text += "dhcp-vendorclass=set:pxe,PXEClient\n";
                for (arch, file) in [(0, "undionly.kpxe"), (7, efi), (9, efi)] {
                    text += &format!("dhcp-match=set:arch{arch},option:client-arch,{arch}\ndhcp-boot=tag:pxe,tag:arch{arch},tag:!ipxe,{file},,{ip}\ndhcp-boot=tag:arch{arch},tag:ipxe,boot.ipxe,,{ip}\n");
                }
            }
            _ => bail!("Unknown network mode"),
        }
        Ok(text)
    }

    fn socket(&self, kind: Type, ip: Ipv4Addr, port: u16) -> Result<Socket> {
        let socket = Socket::new(Domain::IPV4, kind, None)?;
        socket
            .bind_device(Some(self.name.as_bytes()))
            .context("Cannot bind to network interface (NET_RAW)")?;
        socket.set_nonblocking(true)?;
        if kind == Type::STREAM {
            socket.set_reuse_address(true)?;
        }
        socket
            .bind(&SocketAddrV4::new(ip, port).into())
            .with_context(|| {
                format!(
                    "Cannot bind {} port {port} on {} (in use or permission denied)",
                    if kind == Type::STREAM { "TCP" } else { "UDP" },
                    self.name
                )
            })?;
        Ok(socket)
    }

    pub fn listener(&self, port: u16) -> Result<TcpListener> {
        let socket = self.socket(Type::STREAM, self.ip, port)?;
        socket.listen(32)?;
        Ok(TcpListener::from_std(socket.into())?)
    }
}

pub struct Network {
    pub child: EmbeddedProcess,
    pub interface: Interface,
    pub smb: Option<TcpListener>,
    _tftp: tempfile::TempDir,
}

impl Network {
    pub async fn launch(cfg: &Config, data: &Path, windows: bool) -> Result<(Self, TcpListener)> {
        ensure!(
            !DNSMASQ.is_empty(),
            "Missing PXE assets. Build with build/package-plugins.sh"
        );
        let local = interfaces()?;
        let interface = local
            .iter()
            .find(|i| i.id == cfg.interface)
            .context("Select an active IPv4 interface")?
            .clone();
        let config = interface.dns_config(cfg, &local)?;
        for port in [67, 69, 4011] {
            if port != 4011 || cfg.mode == "proxy" {
                interface.socket(Type::DGRAM, Ipv4Addr::UNSPECIFIED, port)?;
            }
        }
        let listener = interface.listener(cfg.port)?;
        let smb = windows.then(|| interface.listener(445)).transpose()?;

        // Only public boot assets are reachable by the unprivileged TFTP server.
        // Keep the private SDK data directory and leases inaccessible to it.
        let tftp = tempfile::Builder::new()
            .prefix("one-kvm-pxe-")
            .tempdir_in("/tmp")?;
        for (name, bytes) in [
            ("undionly.kpxe", BIOS),
            ("snponly.efi", SNP),
            ("ipxe.efi", EFI),
        ] {
            fs::write(tftp.path().join(name), bytes)?;
        }
        fs::write(
            tftp.path().join("boot.ipxe"),
            format!(
                "#!ipxe\nchain --replace --autofree {}/menu.ipxe\n",
                interface.url(cfg.port)
            ),
        )?;
        for file in fs::read_dir(tftp.path())? {
            fs::set_permissions(file?.path(), Permissions::from_mode(0o444))?;
        }
        fs::set_permissions(tftp.path(), Permissions::from_mode(0o755))?;
        ensure!(
            interfaces()?.contains(&interface),
            "Network interface changed"
        );
        let child = EmbeddedProcess::launch(data, DNSMASQ, |command, runtime| {
            let path = EmbeddedProcess::write_config(runtime, "dnsmasq.conf", &config)?;
            command
                .args(["--keep-in-foreground", "--log-facility=-", "--pid-file="])
                .arg(format!("--conf-file={}", path.display()))
                .arg(format!("--tftp-root={}", tftp.path().display()))
                .arg(format!(
                    "--dhcp-leasefile={}/{}.leases",
                    data.display(),
                    interface.ip
                ));
            Ok(())
        })?;
        tokio::time::sleep(Duration::from_millis(180)).await;
        child.status().await.context("dnsmasq failed to start. Check permissions (NET_ADMIN, NET_RAW, NET_BIND_SERVICE) and logs")?;
        Ok((
            Self {
                child,
                interface,
                smb,
                _tftp: tftp,
            },
            listener,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn fixture() -> Interface {
        Interface {
            name: "eth0".into(),
            id: "eth0 192.168.50.1/24".into(),
            ip: Ipv4Addr::new(192, 168, 50, 1),
            mask: Ipv4Addr::new(255, 255, 255, 0),
        }
    }

    #[test]
    fn proxy_only_provides_x86_pxe_services() {
        let nic = fixture();
        let config = nic
            .dns_config(
                &Config {
                    mode: "proxy".into(),
                    ..Config::default()
                },
                &[],
            )
            .unwrap();
        assert!(config.contains("dhcp-range=192.168.50.0,proxy,255.255.255.0"));
        assert!(config.contains("pxe-service=tag:!ipxe,0,One-KVM,undionly.kpxe"));
        assert_eq!(config.matches("boot.ipxe").count(), 3);
        assert_eq!(config.matches("snponly.efi").count(), 2);
        assert!(!config.contains("dhcp-boot="));
        assert!(!config.contains("dhcp-option="));
        assert!(!config.contains("dhcp-ignore-clid"));
    }

    #[test]
    fn pool_and_options_are_bound_to_the_correct_subnet() {
        let nic = fixture();
        let local = std::slice::from_ref(&nic);
        let mut cfg = Config {
            mode: "server".into(),
            pool_start: "192.168.50.100".into(),
            pool_end: "192.168.50.150".into(),
            lease_minutes: 60,
            ..Default::default()
        };
        let text = nic.dns_config(&cfg, local).unwrap();
        assert!(text.contains("dhcp-ignore-clid\n"));
        assert!(text.contains("dhcp-option=option:router\ndhcp-option=option:dns-server\n"));
        assert!(!text.contains("proxy"));
        cfg.gateway = "192.168.50.254".into();
        cfg.dns = "10.0.0.2".into();
        assert!(nic.dns_config(&cfg, local).is_ok());
        for gateway in [
            "192.168.50.100",
            "10.0.0.1",
            "192.168.50.1",
            "192.168.50.255",
            "192.168.50.2\nport=53",
        ] {
            cfg.gateway = gateway.into();
            assert!(nic.dns_config(&cfg, local).is_err());
        }
        cfg.gateway.clear();
        for start in [
            "192.168.50.0",
            "192.168.50.1",
            "192.168.50.151",
            "192.168.51.100",
        ] {
            cfg.pool_start = start.into();
            assert!(nic.dns_config(&cfg, local).is_err());
        }
    }
}
