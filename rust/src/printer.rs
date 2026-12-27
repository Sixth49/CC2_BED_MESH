use crate::i18n::{Argument, Key, LocalizedContext, Message};
use anyhow::{Result, bail};
use rumqttc::{Client, ConnectReturnCode, Event, Packet, QoS};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const DISCOVERY_PORT: u16 = 52700;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscoveredPrinter {
    pub host: String,
    pub name: String,
    pub model: String,
    pub serial: String,
    pub lan_only: bool,
}

#[derive(Clone, Debug)]
pub struct PrinterStatus {
    pub serial: String,
    pub state: i64,
    pub sub_state: i64,
    pub nozzle_temperature: Option<f64>,
    pub nozzle_target: Option<f64>,
    pub bed_temperature: Option<f64>,
    pub bed_target: Option<f64>,
}

impl PrinterStatus {
    pub fn is_idle(&self) -> bool {
        self.state == 1
    }

    pub fn state_key(&self) -> Key {
        state_key(self.state)
    }
}

pub fn state_key(state: i64) -> Key {
    match state {
        0 => Key::Initializing,
        1 => Key::Idle,
        2 => Key::Printing,
        3 | 4 => Key::FilamentOperation,
        5 => Key::BedLeveling,
        6 => Key::PidCalibration,
        7 => Key::VibrationCalibration,
        8 => Key::SelfTest,
        9 => Key::Updating,
        10 => Key::Homing,
        11 => Key::FileTransfer,
        12 => Key::VideoProcessing,
        13 => Key::ExtruderOperation,
        14 => Key::EmergencyStop,
        15 => Key::PowerLossRecovery,
        _ => Key::UnknownPrinterState,
    }
}

fn parse_discovery(payload: &[u8], sender: SocketAddr) -> Option<DiscoveredPrinter> {
    let document = serde_json::from_slice::<Value>(payload).ok()?;
    let result = document.get("result")?.as_object()?;
    let serial = result.get("sn")?.as_str()?.trim();
    if serial.is_empty() {
        return None;
    }
    let lan_only = result.get("lan_status").and_then(Value::as_i64) == Some(1);
    Some(DiscoveredPrinter {
        host: sender.ip().to_string(),
        name: result
            .get("host_name")
            .and_then(Value::as_str)
            .unwrap_or("Elegoo CC2")
            .into(),
        model: result
            .get("machine_model")
            .and_then(Value::as_str)
            .unwrap_or("Centauri Carbon 2")
            .into(),
        serial: serial.into(),
        lan_only,
    })
}

pub fn discover(timeout: Duration, directed_host: Option<&str>) -> Result<Vec<DiscoveredPrinter>> {
    let socket =
        UdpSocket::bind("0.0.0.0:0").localized_context(Message::from(Key::UdpOpenFailed))?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    let request = br#"{"id":0,"method":7000}"#;
    if let Some(host) = directed_host {
        socket.send_to(request, (host.trim(), DISCOVERY_PORT))?;
    } else {
        socket.send_to(request, ("255.255.255.255", DISCOVERY_PORT))?;
    }
    let deadline = Instant::now() + timeout;
    let mut printers = Vec::<DiscoveredPrinter>::new();
    let mut buffer = [0u8; 8192];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buffer) {
            Ok((length, sender)) => {
                if let Some(printer) = parse_discovery(&buffer[..length], sender)
                    && !printers.iter().any(|item| item.serial == printer.serial)
                {
                    printers.push(printer);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    printers.sort_by(|a, b| a.name.cmp(&b.name).then(a.host.cmp(&b.host)));
    Ok(printers)
}

pub fn discover_one(host: &str) -> Result<DiscoveredPrinter> {
    discover(Duration::from_secs(3), Some(host))?
        .into_iter()
        .find(|printer| printer.host == host.trim())
        .ok_or_else(|| anyhow::anyhow!(Message::from(Key::UdpNoResponse)))
}

fn parse_status(serial: String, payload: &Value) -> Result<PrinterStatus> {
    let result = payload
        .get("result")
        .and_then(Value::as_object)
        .localized_context(Message::from(Key::MissingStatusResult))?;
    let machine = result
        .get("machine_status")
        .and_then(Value::as_object)
        .localized_context(Message::from(Key::MissingMachineStatus))?;
    let temperature = |section: &str| {
        let object = result.get(section).and_then(Value::as_object);
        (
            object
                .and_then(|v| v.get("temperature"))
                .and_then(Value::as_f64),
            object.and_then(|v| v.get("target")).and_then(Value::as_f64),
        )
    };
    let (nozzle_temperature, nozzle_target) = temperature("extruder");
    let (bed_temperature, bed_target) = temperature("heater_bed");
    Ok(PrinterStatus {
        serial,
        state: machine.get("status").and_then(Value::as_i64).unwrap_or(-1),
        sub_state: machine
            .get("sub_status")
            .and_then(Value::as_i64)
            .unwrap_or(-1),
        nozzle_temperature,
        nozzle_target,
        bed_temperature,
        bed_target,
    })
}

struct Session {
    client: Client,
    receiver: mpsc::Receiver<std::result::Result<Event, rumqttc::ConnectionError>>,
    serial: String,
    client_id: String,
    request_id: u64,
}

impl Session {
    fn connect(host: &str, password: &str) -> Result<Self> {
        let printer = discover_one(host)?;
        if !printer.lan_only {
            bail!(Message::from(Key::LanOnlyDisabled));
        }
        let serial = printer.serial;
        let nonce = crate::capture::stamp();
        let client_id = format!("1_PC_{}", &nonce[nonce.len().saturating_sub(6)..]);
        let registration_id = format!("{client_id}_req");
        let options = crate::capture::mqtt_options(client_id.clone(), host, password);
        let (client, mut connection) = Client::new(options, 64);
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            for event in connection.iter() {
                if sender.send(event).is_err() {
                    break;
                }
            }
        });
        let session = Self {
            client,
            receiver,
            serial,
            client_id,
            request_id: 0,
        };
        session.wait_connected()?;
        let response_topic = format!(
            "elegoo/{}/{}/api_response",
            session.serial, session.client_id
        );
        let status_topic = format!("elegoo/{}/api_status", session.serial);
        let register_response = format!(
            "elegoo/{}/{}/register_response",
            session.serial, registration_id
        );
        for topic in [&register_response, &response_topic, &status_topic] {
            session.client.subscribe(topic, QoS::AtLeastOnce)?;
        }
        session.client.publish(
            format!("elegoo/{}/api_register", session.serial),
            QoS::AtLeastOnce,
            false,
            json!({"client_id":session.client_id,"request_id":registration_id}).to_string(),
        )?;
        session.wait_registration(&register_response)?;
        Ok(session)
    }

    fn wait_connected(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .localized_context(Message::from(Key::MqttNoResponse))?;
            match self.receiver.recv_timeout(remaining) {
                Ok(Ok(Event::Incoming(Packet::ConnAck(ack)))) => match ack.code {
                    ConnectReturnCode::Success => return Ok(()),
                    ConnectReturnCode::BadUserNamePassword | ConnectReturnCode::NotAuthorized => {
                        bail!(Message::from(Key::MqttPasswordRejected))
                    }
                    code => bail!(Message::new(
                        Key::MqttConnectionRejected,
                        vec![Argument::Text(format!("{:?}", code))]
                    )),
                },
                Ok(Err(error)) => return Err(error.into()),
                Ok(_) => {}
                Err(_) => bail!(Message::from(Key::MqttNoResponse)),
            }
        }
    }

    fn wait_registration(&self, topic: &str) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .localized_context(Message::from(Key::MqttRegistrationFailed))?;
            match self.receiver.recv_timeout(remaining) {
                Ok(Ok(Event::Incoming(Packet::Publish(publish)))) if publish.topic == topic => {
                    let payload: Value = serde_json::from_slice(&publish.payload)?;
                    if payload.get("client_id").and_then(Value::as_str)
                        == Some(self.client_id.as_str())
                        && payload.get("error").and_then(Value::as_str) == Some("ok")
                    {
                        return Ok(());
                    }
                    bail!(Message::new(
                        Key::MqttRegistrationRejected,
                        vec![
                            payload
                                .get("error")
                                .and_then(Value::as_str)
                                .map_or(Argument::Key(Key::UnknownError), |value| Argument::Text(
                                    value.to_owned()
                                ))
                        ]
                    ));
                }
                Ok(Err(error)) => return Err(error.into()),
                Ok(_) => {}
                Err(_) => bail!(Message::from(Key::MqttRegistrationFailed)),
            }
        }
    }

    fn request(&mut self, method: u64, params: Value) -> Result<Value> {
        self.request_id += 1;
        let id = self.request_id;
        self.client.publish(
            format!("elegoo/{}/{}/api_request", self.serial, self.client_id),
            QoS::AtLeastOnce,
            false,
            json!({"id":id,"method":method,"params":params}).to_string(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .localized_context(Message::from(Key::PrinterResponseTimeout))?;
            match self.receiver.recv_timeout(remaining) {
                Ok(Ok(Event::Incoming(Packet::Publish(publish))))
                    if publish.topic.ends_with("/api_response") =>
                {
                    let payload: Value = serde_json::from_slice(&publish.payload)?;
                    if payload.get("id").and_then(Value::as_u64) != Some(id) {
                        continue;
                    }
                    if let Some(code) = payload
                        .pointer("/result/error_code")
                        .and_then(Value::as_i64)
                        && code != 0
                    {
                        bail!(Message::new(
                            Key::PrinterCommandFailed,
                            vec![
                                Argument::Text(code.to_string()),
                                Argument::Text(method.to_string())
                            ]
                        ));
                    }
                    return Ok(payload);
                }
                Ok(Err(error)) => return Err(error.into()),
                Ok(_) => {}
                Err(_) => bail!(Message::from(Key::PrinterResponseTimeout)),
            }
        }
    }

    fn status(&mut self) -> Result<PrinterStatus> {
        parse_status(self.serial.clone(), &self.request(1002, json!({}))?)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.client.disconnect();
    }
}

pub fn fetch_status(host: &str, password: &str) -> Result<PrinterStatus> {
    Session::connect(host, password)?.status()
}

pub fn mesh_gcode(
    grid: u8,
    soak_minutes: u8,
    bed_temperature: u16,
) -> Result<(&'static str, String)> {
    if soak_minutes > 60 {
        bail!(Message::from(Key::SoakOutOfRange));
    }
    if bed_temperature > 120 {
        bail!(Message::from(Key::BedTemperatureOutOfRange));
    }
    let heating = if bed_temperature == 0 {
        String::new()
    } else {
        format!("M140 S{bed_temperature}\nM190 S{bed_temperature}\n")
    };
    let soak = if soak_minutes == 0 {
        String::new()
    } else {
        format!("G4 P{}\n", u64::from(soak_minutes) * 60_000)
    };
    match grid {
        11 => Ok((
            "cc2_bed_mesh_11.gcode",
            format!(
                "; CC2 Bed Mesh - standard saved calibration\nG28\n{heating}{soak}BED_MESH_CALIBRATE PROFILE=default BED_TEMP={bed_temperature}\nM400\nSAVE_CONFIG\nM400\n"
            ),
        )),
        4 => Ok((
            "cc2_bed_mesh_4.gcode",
            format!(
                "; CC2 Bed Mesh - temporary diagnostic mesh\nG28\n{heating}{soak}BED_MESH_CALIBRATE PROFILE=cc2_bed_mesh_4 PROBE_COUNT=4,4 BED_TEMP={bed_temperature}\nM400\n"
            ),
        )),
        _ => bail!(Message::from(Key::UnsupportedGrid)),
    }
}

fn upload_file(host: &str, password: &str, name: &str, body: &[u8]) -> Result<()> {
    if body.is_empty() {
        bail!(Message::from(Key::EmptyGcode));
    }
    let address = (host.trim(), 80)
        .to_socket_addrs()?
        .next()
        .localized_context(Message::from(Key::HttpUploadAddressFailed))?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(8))
        .localized_context(Message::from(Key::HttpConnectFailed))?;
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    let digest = md5::compute(body);
    let headers = format!(
        "PUT /upload HTTP/1.1\r\nHost: {host}\r\nUser-Agent: ElegooLink/1.3.6\r\nAccept: application/json\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nContent-Range: bytes 0-{}/{}\r\nX-File-Name: {name}\r\nX-File-MD5: {digest:x}\r\nX-Token: {password}\r\nConnection: close\r\n\r\n",
        body.len(),
        body.len() - 1,
        body.len()
    );
    stream.write_all(headers.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .localized_context(Message::from(Key::InvalidHttpResponse))?;
    let header = String::from_utf8_lossy(&response[..split]);
    if !header.starts_with("HTTP/1.1 200") && !header.starts_with("HTTP/1.0 200") {
        bail!(Message::new(
            Key::GcodeUploadRejected,
            vec![
                header
                    .lines()
                    .next()
                    .map_or(Argument::Key(Key::HttpError), |value| Argument::Text(
                        value.to_owned()
                    ))
            ]
        ));
    }
    let payload: Value = serde_json::from_slice(&response[split + 4..])
        .localized_context(Message::from(Key::InvalidUploadResponse))?;
    if payload.get("error_code").and_then(Value::as_i64) != Some(0) {
        bail!(Message::new(
            Key::GcodeRejected,
            vec![Argument::Text(payload.to_string())]
        ));
    }
    Ok(())
}

pub fn start_auto_leveling(
    host: &str,
    password: &str,
    grid: u8,
    soak_minutes: u8,
    bed_temperature: u16,
) -> Result<()> {
    let mut session = Session::connect(host, password)?;
    let status = session.status()?;
    if !status.is_idle() {
        bail!(Message::new(
            Key::PrinterBusy,
            vec![Argument::Key(status.state_key())]
        ));
    }
    let (name, gcode) = mesh_gcode(grid, soak_minutes, bed_temperature)?;
    upload_file(host, password, name, gcode.as_bytes())?;
    let status = session.status()?;
    if !status.is_idle() {
        bail!(Message::new(
            Key::PrinterStateChanged,
            vec![Argument::Key(status.state_key())]
        ));
    }
    session.request(
        1020,
        json!({
            "storage_media":"local",
            "filename":name,
            "config":{
                "delay_video":false,
                "printer_check":false,
                "print_layout":"A",
                "bedlevel_force":false,
                "slot_map":[]
            }
        }),
    )?;
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "tests use unwrap for concise failure reporting"
)]
mod tests {
    use super::*;

    #[test]
    fn standard_job_saves_default_and_diagnostic_does_not() {
        let (_, standard) = mesh_gcode(11, 5, 60).unwrap();
        assert!(!standard.contains("PROBE_COUNT"));
        assert!(standard.contains("SAVE_CONFIG"));
        assert!(standard.contains("M140 S60\nM190 S60\nG4 P300000\n"));
        let (_, diagnostic) = mesh_gcode(4, 0, 80).unwrap();
        assert!(diagnostic.contains("PROBE_COUNT=4,4"));
        assert!(diagnostic.contains("M190 S80"));
        assert!(diagnostic.contains("BED_TEMP=80"));
        assert!(!diagnostic.contains("SAVE_CONFIG"));
        assert!(!diagnostic.contains("G4 "));
        let (_, unheated) = mesh_gcode(4, 0, 0).unwrap();
        assert!(!unheated.contains("M140"));
        assert!(!unheated.contains("M190"));
        assert!(unheated.contains("BED_TEMP=0"));
        assert!(mesh_gcode(11, 0, 121).is_err());
    }

    #[test]
    fn status_parser_reads_temperatures() {
        let payload = json!({"result":{"machine_status":{"status":1,"sub_status":0},"extruder":{"temperature":25.5,"target":0},"heater_bed":{"temperature":24.0,"target":60}}});
        let status = parse_status("serial".into(), &payload).unwrap();
        assert!(status.is_idle());
        assert_eq!(status.bed_target, Some(60.0));
    }

    #[test]
    fn empty_upload_is_rejected_before_network_access() {
        let error = upload_file("invalid.local", "secret", "mesh.gcode", &[]).unwrap_err();
        assert!(error.to_string().contains("пустой"));
    }
}
