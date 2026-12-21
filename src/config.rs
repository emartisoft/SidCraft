// SPDX-License-Identifier: GPL-3.0-only

//! CLI configuration, authentication token, and IP allowlist for the
//! HTTP audio stream and remote control servers.

use clap::Parser;
use ipnet::IpNet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use subtle::ConstantTimeEq;

/// Command-line arguments for SidCraft and its network servers.
#[derive(Parser, Debug, Clone)]
#[command(name = "sidcraft", about = "SidCraft SID player with LAN audio streaming & remote control")]
pub struct CliArgs {
    /// Render audio without opening the GUI.
    #[command(subcommand)]
    pub command: Option<CliCommand>,

    /// Optional SID tune (.sid) or playlist (.m3u) file to open on startup.
    pub file: Option<PathBuf>,

    /// Bind address for the audio stream HTTP server.
    #[arg(long, default_value = "0.0.0.0")]
    pub stream_bind: IpAddr,

    /// Port for the audio stream HTTP server.
    #[arg(long, default_value_t = 6581)]
    pub stream_port: u16,

    /// Bind address for the control web/WebSocket server.
    #[arg(long, default_value = "0.0.0.0")]
    pub control_bind: IpAddr,

    /// Port for the control web/WebSocket server.
    #[arg(long, default_value_t = 8580)]
    pub control_port: u16,

    /// Optional authentication token for /stream, /pcm, and /ws.
    /// Disabled by default so LAN clients can connect without a token.
    #[arg(long)]
    pub token: Option<String>,

    /// Optional CIDR subnet(s) allowed to connect (e.g. 192.168.1.0/24).
    /// May be specified multiple times. If omitted, all LAN/local clients are allowed.
    #[arg(long = "allow-ip", value_name = "CIDR")]
    pub allow_ip: Vec<IpNet>,
}

/// Headless command-line actions that exit without opening the window.
#[derive(clap::Subcommand, Debug, Clone)]
pub enum CliCommand {
    /// Render a SID tune or playlist to WAV/FLAC/MP3.
    Render(RenderArgs),
}

/// Arguments for `sidcraft render`.
#[derive(clap::Args, Debug, Clone)]
pub struct RenderArgs {
    /// SID tune (.sid) or playlist (.m3u) to render.
    pub input: PathBuf,

    /// Output directory (defaults to the input file's folder).
    #[arg(short, long)]
    pub output: Option<PathBuf>,

    /// Subsong to render (defaults to the tune's start song).
    #[arg(long)]
    pub subsong: Option<u16>,

    /// Render duration in seconds (ignored when HVSC song lengths are known).
    #[arg(long, default_value_t = 180.0)]
    pub duration: f32,

    /// Write a WAV file (the default).
    #[arg(long)]
    pub wav: bool,

    /// Write a FLAC file (requires ffmpeg).
    #[arg(long)]
    pub flac: bool,

    /// Write an MP3 file (requires ffmpeg).
    #[arg(long)]
    pub mp3: bool,

    /// MP3 bitrate in kbps.
    #[arg(long, default_value_t = 192)]
    pub mp3_bitrate: u32,
}

impl RenderArgs {
    /// The format selected by the flags; WAV when none is given.
    pub fn format(&self) -> crate::engine::export::ExportFormat {
        use crate::engine::export::ExportFormat;
        if self.flac {
            ExportFormat::Flac
        } else if self.mp3 {
            ExportFormat::Mp3
        } else {
            ExportFormat::Wav
        }
    }
}

/// Validated runtime server configuration shared across stream & control servers.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub file: Option<PathBuf>,
    pub render: Option<RenderArgs>,
    pub stream_addr: SocketAddr,
    pub control_addr: SocketAddr,
    pub token: Option<String>,
    pub allow_ips: Vec<IpNet>,
}

impl ServerConfig {
    /// Parses CLI arguments and builds a validated `ServerConfig`.
    pub fn from_cli() -> Result<Self, String> {
        let args = CliArgs::try_parse().map_err(|e| e.to_string())?;
        Self::from_args(args)
    }

    /// Builds a `ServerConfig` from parsed `CliArgs`.
    pub fn from_args(args: CliArgs) -> Result<Self, String> {
        let token = match args.token {
            Some(t) if t.trim().is_empty() => None,
            other => other,
        };

        Ok(Self {
            file: args.file,
            render: match args.command {
                Some(CliCommand::Render(args)) => Some(args),
                None => None,
            },
            stream_addr: SocketAddr::new(args.stream_bind, args.stream_port),
            control_addr: SocketAddr::new(args.control_bind, args.control_port),
            token,
            allow_ips: args.allow_ip,
        })
    }

    /// Constant-time token verification. Returns `true` when token auth is disabled.
    pub fn verify_token(&self, candidate: Option<&str>) -> bool {
        let Some(expected) = self.token.as_deref() else {
            return true;
        };
        let Some(given) = candidate else {
            return false;
        };
        let expected = expected.as_bytes();
        let given = given.as_bytes();
        if expected.len() != given.len() {
            return false;
        }
        expected.ct_eq(given).into()
    }

    /// Checks whether a peer IP address is permitted by `--allow-ip`.
    /// When no `--allow-ip` filters are configured, all IPs are allowed.
    pub fn is_ip_allowed(&self, addr: IpAddr) -> bool {
        if self.allow_ips.is_empty() {
            return true;
        }
        let normalized = match addr {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
            v4 => v4,
        };
        self.allow_ips.iter().any(|net| net.contains(&normalized))
    }
}

/// Registers `_sidradio._tcp.local.` (port 6581, TXT `path=/stream`) and
/// `_sidcontrol._tcp.local.` (port 8580) via mDNS-SD for whichever services are
/// enabled. Returns `None` if neither service is enabled or mDNS fails to start.
pub fn start_mdns(
    config: &ServerConfig,
    stream_enabled: bool,
    control_enabled: bool,
) -> Option<mdns_sd::ServiceDaemon> {
    if !stream_enabled && !control_enabled {
        return None;
    }

    let daemon = match mdns_sd::ServiceDaemon::new() {
        Ok(d) => d,
        Err(_e) => {
            // tracing::warn!("Failed to start mDNS daemon: {_e}");
            return None;
        }
    };

    let host_label = "sidcraft.local.";
    if stream_enabled {
        let stream_props = [("path", "/stream")];
        match mdns_sd::ServiceInfo::new(
            "_sidradio._tcp.local.",
            "SidCraft Radio",
            host_label,
            "",
            config.stream_addr.port(),
            &stream_props[..],
        ) {
            Ok(info) => {
                let info = info.enable_addr_auto();
                if let Err(_e) = daemon.register(info) {
                    // tracing::warn!("Failed to register _sidradio._tcp mDNS service: {_e}");
                } else {
                    // tracing::info!(
                    //     port = config.stream_addr.port(),
                    //     "Registered mDNS service _sidradio._tcp.local."
                    // );
                }
            }
            Err(_e) => {
                // tracing::warn!("Failed to build _sidradio._tcp ServiceInfo: {_e}");
            }
        }
    }

    if control_enabled {
        match mdns_sd::ServiceInfo::new(
            "_sidcontrol._tcp.local.",
            "SidCraft Control",
            host_label,
            "",
            config.control_addr.port(),
            None,
        ) {
            Ok(info) => {
                let info = info.enable_addr_auto();
                if let Err(_e) = daemon.register(info) {
                    // tracing::warn!("Failed to register _sidcontrol._tcp mDNS service: {_e}");
                } else {
                    // tracing::info!(
                    //     port = config.control_addr.port(),
                    //     "Registered mDNS service _sidcontrol._tcp.local."
                    // );
                }
            }
            Err(_e) => {
                // tracing::warn!("Failed to build _sidcontrol._tcp ServiceInfo: {_e}");
            }
        }
    }

    Some(daemon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_disabled_by_default_allows_all() {
        let cfg = ServerConfig::from_args(CliArgs {
            command: None,
            file: None,
            stream_bind: "0.0.0.0".parse().expect("valid ip"),
            stream_port: 6581,
            control_bind: "0.0.0.0".parse().expect("valid ip"),
            control_port: 8580,
            token: None,
            allow_ip: vec![],
        })
        .expect("valid config");

        assert!(cfg.verify_token(None));
        assert!(cfg.verify_token(Some("anything")));
    }

    #[test]
    fn token_verification_is_constant_time_and_exact_when_set() {
        let cfg = ServerConfig::from_args(CliArgs {
            command: None,
            file: None,
            stream_bind: "0.0.0.0".parse().expect("valid ip"),
            stream_port: 6581,
            control_bind: "0.0.0.0".parse().expect("valid ip"),
            control_port: 8580,
            token: Some("secret-token-123".to_string()),
            allow_ip: vec![],
        })
        .expect("valid config");

        assert!(cfg.verify_token(Some("secret-token-123")));
        assert!(!cfg.verify_token(Some("secret-token-124")));
        assert!(!cfg.verify_token(Some("secret-token")));
        assert!(!cfg.verify_token(Some("")));
        assert!(!cfg.verify_token(None));
    }

    #[test]
    fn cidr_allowlist_filters_ips_and_unmaps_v6() {
        let net: IpNet = "192.168.1.0/24".parse().expect("valid cidr");
        let cfg = ServerConfig::from_args(CliArgs {
            command: None,
            file: None,
            stream_bind: "0.0.0.0".parse().expect("valid ip"),
            stream_port: 6581,
            control_bind: "0.0.0.0".parse().expect("valid ip"),
            control_port: 8580,
            token: Some("tok".to_string()),
            allow_ip: vec![net],
        })
        .expect("valid config");

        assert!(cfg.is_ip_allowed("192.168.1.42".parse().expect("ip")));
        assert!(cfg.is_ip_allowed("::ffff:192.168.1.42".parse().expect("ip")));
        assert!(!cfg.is_ip_allowed("10.0.0.5".parse().expect("ip")));
    }
}
