//! Project-independent, grant-bound serial-port custody for the native MCP owner.
//! No operation records terminal bytes or credentials; the host owns permission,
//! durable Work attribution and intentionally saved artifacts.
use serde::Serialize;
use serialport::{DataBits, FlowControl, Parity, SerialPort, SerialPortType, StopBits};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_SESSIONS: usize = 8;
const MAX_TRANSFER_BYTES: usize = 64 * 1024;
const MAX_PORT_NAME_UNITS: usize = 260;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Fault {
    InvalidArgument,
    PermissionDenied,
    SessionNotFound,
    CapacityReached,
    DeviceUnavailable,
    DeviceIo,
}

impl Fault {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidArgument => "SERIAL_INVALID_ARGUMENT",
            Self::PermissionDenied => "SERIAL_ACCESS_DENIED",
            Self::SessionNotFound => "SERIAL_SESSION_NOT_FOUND",
            Self::CapacityReached => "SERIAL_SESSION_LIMIT",
            Self::DeviceUnavailable => "SERIAL_DEVICE_UNAVAILABLE",
            Self::DeviceIo => "SERIAL_IO_ERROR",
        }
    }
}

/// Issued by the privileged host only after authenticating principal identity
/// and locally authorizing an exact device. Never deserialize from MCP args.
pub struct PortGrant {
    principal: String,
    port: String,
    work_id: Option<String>,
    may_write: bool,
}

impl PortGrant {
    pub fn approved(
        principal: &str,
        selected_port: &str,
        work_id: Option<&str>,
        may_write: bool,
    ) -> Result<Self, Fault> {
        let principal = principal.trim();
        let port = selected_port.trim();
        if principal.is_empty()
            || principal.len() > 128
            || !principal.is_ascii()
            || !valid_port(port)
            || work_id.is_some_and(|id| id.is_empty() || id.len() > 160 || !id.is_ascii())
        {
            return Err(Fault::InvalidArgument);
        }
        Ok(Self {
            principal: principal.to_owned(),
            port: port.to_owned(),
            work_id: work_id.map(str::to_owned),
            may_write,
        })
    }
}

fn valid_port(port: &str) -> bool {
    !port.is_empty()
        && port.encode_utf16().count() <= MAX_PORT_NAME_UNITS
        && !port.chars().any(|ch| ch == '\0' || ch.is_control())
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub baud_rate: u32,
    pub data_bits: u8,
    pub stop_bits: u8,
    pub parity: ParitySetting,
    pub flow_control: FlowSetting,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ParitySetting {
    None,
    Odd,
    Even,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FlowSetting {
    None,
    Software,
    Hardware,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            baud_rate: 115_200,
            data_bits: 8,
            stop_bits: 1,
            parity: ParitySetting::None,
            flow_control: FlowSetting::None,
            timeout_ms: 250,
        }
    }
}

impl Settings {
    fn validate(self) -> Result<(), Fault> {
        if !(300..=4_000_000).contains(&self.baud_rate)
            || !matches!(self.data_bits, 5..=8)
            || !matches!(self.stop_bits, 1..=2)
            || !(20..=2000).contains(&self.timeout_ms)
        {
            return Err(Fault::InvalidArgument);
        }
        Ok(())
    }
    fn open(self, port: &str) -> Result<Box<dyn SerialPort>, Fault> {
        self.validate()?;
        let bits = match self.data_bits {
            5 => DataBits::Five,
            6 => DataBits::Six,
            7 => DataBits::Seven,
            8 => DataBits::Eight,
            _ => return Err(Fault::InvalidArgument),
        };
        let stop = if self.stop_bits == 1 {
            StopBits::One
        } else {
            StopBits::Two
        };
        let parity = match self.parity {
            ParitySetting::None => Parity::None,
            ParitySetting::Odd => Parity::Odd,
            ParitySetting::Even => Parity::Even,
        };
        let flow = match self.flow_control {
            FlowSetting::None => FlowControl::None,
            FlowSetting::Software => FlowControl::Software,
            FlowSetting::Hardware => FlowControl::Hardware,
        };
        // Port selection and permission are checked by the host; device control
        // lines are driver-dependent and must be made visible in the UI.
        serialport::new(port, self.baud_rate)
            .data_bits(bits)
            .stop_bits(stop)
            .parity(parity)
            .flow_control(flow)
            .timeout(Duration::from_millis(self.timeout_ms))
            .open()
            .map_err(|_| Fault::DeviceUnavailable)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortDescription {
    pub port_name: String,
    pub port_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usb_vid: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usb_pid: Option<u16>,
}

pub fn list_ports() -> Result<Vec<PortDescription>, Fault> {
    let mut ports = serialport::available_ports()
        .map_err(|_| Fault::DeviceUnavailable)?
        .into_iter()
        .filter(|p| valid_port(&p.port_name))
        .map(|p| {
            let (port_type, usb_vid, usb_pid) = match p.port_type {
                SerialPortType::UsbPort(device) => ("usb", Some(device.vid), Some(device.pid)),
                SerialPortType::PciPort => ("pci", None, None),
                SerialPortType::BluetoothPort => ("bluetooth", None, None),
                SerialPortType::Unknown => ("unknown", None, None),
            };
            PortDescription {
                port_name: p.port_name,
                port_type,
                usb_vid,
                usb_pid,
            }
        })
        .collect::<Vec<_>>();
    ports.sort_by(|left, right| left.port_name.cmp(&right.port_name));
    Ok(ports)
}

trait PortIo: Read + Write + Send {}
impl<T: Read + Write + Send> PortIo for T {}

struct OpenPort {
    principal: String,
    selected_port: String,
    work_id: Option<String>,
    may_write: bool,
    settings: Settings,
    opened_at_ms: u64,
    bytes_read: u64,
    bytes_written: u64,
    device: Box<dyn PortIo>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub session_id: String,
    pub selected_port: String,
    pub work_id: Option<String>,
    pub settings: Settings,
    pub opened_at_ms: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub may_write: bool,
}

pub struct Sessions {
    ports: HashMap<String, OpenPort>,
}

impl Default for Sessions {
    fn default() -> Self {
        Self::new()
    }
}

impl Sessions {
    pub fn new() -> Self {
        Self {
            ports: HashMap::new(),
        }
    }

    /// An exact host-issued port grant is mandatory. Serial open is exclusive:
    /// reopening an already owned port never steals its existing handle.
    pub fn open(&mut self, grant: PortGrant, settings: Settings) -> Result<SessionInfo, Fault> {
        settings.validate()?;
        if self.ports.len() >= MAX_SESSIONS {
            return Err(Fault::CapacityReached);
        }
        if self
            .ports
            .values()
            .any(|item| item.selected_port.eq_ignore_ascii_case(&grant.port))
        {
            return Err(Fault::DeviceUnavailable);
        }
        let device = settings.open(&grant.port)?;
        self.insert(grant, settings, Box::new(SerialAdapter(device)))
    }

    fn insert(
        &mut self,
        grant: PortGrant,
        settings: Settings,
        device: Box<dyn PortIo>,
    ) -> Result<SessionInfo, Fault> {
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|_| Fault::DeviceUnavailable)?;
        let session_id = format!("ser_{:032x}", u128::from_be_bytes(random));
        let opened_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Fault::DeviceUnavailable)?
            .as_millis() as u64;
        self.ports.insert(
            session_id.clone(),
            OpenPort {
                principal: grant.principal,
                selected_port: grant.port,
                work_id: grant.work_id,
                may_write: grant.may_write,
                settings,
                opened_at_ms,
                bytes_read: 0,
                bytes_written: 0,
                device,
            },
        );
        self.status(&session_id, self.ports[&session_id].principal.as_str())
    }

    fn owned(&self, principal: &str, session_id: &str) -> Result<&OpenPort, Fault> {
        let selected = self.ports.get(session_id).ok_or(Fault::SessionNotFound)?;
        if selected.principal != principal {
            return Err(Fault::PermissionDenied);
        }
        Ok(selected)
    }

    fn owned_mut(&mut self, principal: &str, session_id: &str) -> Result<&mut OpenPort, Fault> {
        let selected = self
            .ports
            .get_mut(session_id)
            .ok_or(Fault::SessionNotFound)?;
        if selected.principal != principal {
            return Err(Fault::PermissionDenied);
        }
        Ok(selected)
    }

    pub fn status(&self, session_id: &str, principal: &str) -> Result<SessionInfo, Fault> {
        let port = self.owned(principal, session_id)?;
        Ok(SessionInfo {
            session_id: session_id.to_owned(),
            selected_port: port.selected_port.clone(),
            work_id: port.work_id.clone(),
            settings: port.settings,
            opened_at_ms: port.opened_at_ms,
            bytes_read: port.bytes_read,
            bytes_written: port.bytes_written,
            may_write: port.may_write,
        })
    }

    /// A single bounded OS read; a timeout returns empty bytes. No transcript
    /// is saved by this owner or copied to Activity.
    pub fn read(
        &mut self,
        session_id: &str,
        principal: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, Fault> {
        if max_bytes == 0 || max_bytes > MAX_TRANSFER_BYTES {
            return Err(Fault::InvalidArgument);
        }
        let port = self.owned_mut(principal, session_id)?;
        let mut buffer = vec![0_u8; max_bytes];
        let count = match port.device.read(&mut buffer) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::TimedOut => 0,
            Err(_) => return Err(Fault::DeviceIo),
        };
        buffer.truncate(count);
        port.bytes_read = port.bytes_read.saturating_add(count as u64);
        Ok(buffer)
    }

    /// One bounded non-idempotent write, never automatically retried. The
    /// caller learns the *actual* count and must decide how to handle partial IO.
    pub fn write(
        &mut self,
        session_id: &str,
        principal: &str,
        bytes: &[u8],
    ) -> Result<usize, Fault> {
        if bytes.is_empty() || bytes.len() > MAX_TRANSFER_BYTES {
            return Err(Fault::InvalidArgument);
        }
        let port = self.owned_mut(principal, session_id)?;
        if !port.may_write {
            return Err(Fault::PermissionDenied);
        }
        let written = port.device.write(bytes).map_err(|_| Fault::DeviceIo)?;
        port.bytes_written = port.bytes_written.saturating_add(written as u64);
        Ok(written)
    }

    pub fn close(&mut self, session_id: &str, principal: &str) -> Result<(), Fault> {
        self.owned(principal, session_id)?;
        self.ports.remove(session_id);
        Ok(())
    }

    pub fn close_principal(&mut self, principal: &str) {
        self.ports.retain(|_, port| port.principal != principal);
    }

    pub fn count(&self) -> usize {
        self.ports.len()
    }
}

struct SerialAdapter(Box<dyn SerialPort>);
impl Read for SerialAdapter {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}
impl Write for SerialAdapter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn invalid_authorization_and_device_settings_fail_before_open() {
        assert_eq!(
            PortGrant::approved("", "COM3", None, true).err(),
            Some(Fault::InvalidArgument)
        );
        assert_eq!(
            PortGrant::approved("principal", "COM\0", None, true).err(),
            Some(Fault::InvalidArgument)
        );
        let mut manager = Sessions::new();
        let valid = PortGrant::approved("principal", "COM99999", None, true).unwrap();
        let invalid_settings = Settings {
            baud_rate: 0,
            ..Settings::default()
        };
        assert_eq!(
            manager.open(valid, invalid_settings).err(),
            Some(Fault::InvalidArgument)
        );
        assert_eq!(manager.count(), 0);
    }

    #[test]
    fn session_identity_custody_and_bytes_are_separate_from_transcript() {
        let mut manager = Sessions::new();
        let grant = PortGrant::approved("owner", "COM41", Some("work"), true).unwrap();
        let opened = manager
            .insert(
                grant,
                Settings::default(),
                Box::new(Cursor::new(vec![1, 2, 3])),
            )
            .unwrap();
        assert!(opened.session_id.starts_with("ser_"));
        assert_eq!(opened.work_id.as_deref(), Some("work"));
        assert_eq!(
            manager.read(&opened.session_id, "other", 1).err(),
            Some(Fault::PermissionDenied)
        );
        assert_eq!(
            manager.read(&opened.session_id, "owner", 2).unwrap(),
            vec![1, 2]
        );
        assert_eq!(
            manager.read(&opened.session_id, "owner", 2).unwrap(),
            vec![3]
        );
        let current = manager.status(&opened.session_id, "owner").unwrap();
        assert_eq!(current.bytes_read, 3);
        assert_eq!(current.bytes_written, 0);
        assert_eq!(
            manager.close(&opened.session_id, "other"),
            Err(Fault::PermissionDenied)
        );
        manager.close(&opened.session_id, "owner").unwrap();
        assert_eq!(manager.count(), 0);
        assert_eq!(
            manager.read(&opened.session_id, "owner", 1).err(),
            Some(Fault::SessionNotFound)
        );
    }

    #[test]
    fn read_only_session_cannot_write_or_exceed_bounded_io() {
        let mut manager = Sessions::new();
        let grant = PortGrant::approved("owner", "COM42", None, false).unwrap();
        let opened = manager
            .insert(grant, Settings::default(), Box::new(Cursor::new(vec![1])))
            .unwrap();
        assert_eq!(
            manager.write(&opened.session_id, "owner", b"abc"),
            Err(Fault::PermissionDenied)
        );
        assert_eq!(
            manager.read(&opened.session_id, "owner", 0).err(),
            Some(Fault::InvalidArgument)
        );
        assert_eq!(
            manager
                .read(&opened.session_id, "owner", MAX_TRANSFER_BYTES + 1)
                .err(),
            Some(Fault::InvalidArgument)
        );
        assert_eq!(
            manager.write(
                &opened.session_id,
                "owner",
                &vec![0; MAX_TRANSFER_BYTES + 1]
            ),
            Err(Fault::InvalidArgument)
        );
        manager.close_principal("owner");
        assert_eq!(manager.count(), 0);
    }

    #[test]
    fn authorized_write_tracks_exact_bytes_not_contents() {
        let mut manager = Sessions::new();
        let grant = PortGrant::approved("owner", "COM43", None, true).unwrap();
        let opened = manager
            .insert(
                grant,
                Settings::default(),
                Box::new(Cursor::new(Vec::new())),
            )
            .unwrap();
        assert_eq!(manager.write(&opened.session_id, "owner", b"safe"), Ok(4));
        assert_eq!(
            manager
                .status(&opened.session_id, "owner")
                .unwrap()
                .bytes_written,
            4
        );
    }
}
