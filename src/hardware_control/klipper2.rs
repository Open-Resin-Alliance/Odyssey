use std::{collections::HashMap, fmt::Display, sync::Arc, time::Duration};

use poem_openapi::Enum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{io, net::UnixStream, sync::{RwLock, mpsc::{self, error::TryRecvError::{Disconnected, Empty}}, oneshot}, time::timeout};
use tokio_stream::wrappers::WatchStream;
use tokio_util::sync::CancellationToken;
use tracing::instrument;

use crate::error::OdysseyError;




#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KlipperResponseObject {
    pub id: Option<String>,
    pub source: Option<String>,
    pub result: Option<Value>,
    pub params: Option<Value>,
    #[serde(rename = "eventtime")]
    pub event_time: Option<f32>,
}
impl Display for KlipperResponseObject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self)
    }
}
impl KlipperResponseObject {
    #[instrument(skip_all, level = "debug", ret)]
    fn from_bytes(bytes: &[u8]) -> Result<KlipperResponseObject, serde_json::Error> {
        match serde_json::from_slice::<KlipperResponseObject>(bytes) {
            Ok(val) => Ok(val),
            Err(err) => {
                tracing::debug!(
                    "Encountered Error while parsing Klipper Response: {}",
                    err
                );
                if let Ok(response_string) = serde_json::from_slice::<String>(bytes)
                {
                    tracing::trace!("Raw response string: {:?}", response_string);
                } else {
                    tracing::trace!("Unparsed Data: {:?}", bytes);
                }
                Err(err)
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Enum)]
pub enum KlipperRequestMethod {
    #[serde(rename = "emergency_stop")]
    EmergencyStop,

    #[serde(rename = "objects/list")]
    ObjectsList,
    #[serde(rename = "objects/query")]
    ObjectsQuery,
    #[serde(rename = "objects/subscribe")]
    ObjectsSubscribe,

    #[serde(rename = "gcode/script")]
    GcodeScript,
    #[serde(rename = "gcode/restart")]
    GcodeRestart,
    #[serde(rename = "gcode/firmware_restart")]
    GcodeFirmwareRestart,
    #[serde(rename = "gcode/subscribe_output")]
    GcodeSubscribeOutput,
}

pub struct KlipperRequestWithCallback(KlipperRequest,Option<oneshot::Sender<Value>>);


#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KlipperRequest {
    pub id: String,
    pub method: KlipperRequestMethod,
    pub params: Option<Value>,
}
impl KlipperRequest {
    fn emergency_stop(id: &str) -> KlipperRequest {
        KlipperRequest {
            id: id.to_string(),
            method: KlipperRequestMethod::EmergencyStop,
            params: None,
        }
    }

    fn objects_list(id: &str) -> KlipperRequest {
        KlipperRequest {
            id: id.to_string(),
            method: KlipperRequestMethod::ObjectsList,
            params: None,
        }
    }

    fn objects_query(id: &str, objects: HashMap<String, Option<Vec<String>>>) -> KlipperRequest {
        KlipperRequest {
            id: id.to_string(),
            method: KlipperRequestMethod::ObjectsQuery,
            params: Some(json!({
                "objects": objects
            })),
        }
    }

    fn objects_subscribe(
        id: &str,
        objects: &HashMap<&str, Option<Vec<&str>>>,
        source: &str,
    ) -> KlipperRequest {
        KlipperRequest {
            id: id.to_string(),
            method: KlipperRequestMethod::ObjectsSubscribe,
            params: Some(json!({
                "objects": objects,
                "response_template": {
                    "source": source
                }
            })),
        }
    }

    fn gcode_script(id: &str, script: &str) -> KlipperRequest {
        KlipperRequest {
            id: id.to_string(),
            method: KlipperRequestMethod::GcodeScript,
            params: Some(json!({
                "script": script
            })),
        }
    }

    fn gcode_restart(id: &str) -> KlipperRequest {
        KlipperRequest {
            id: id.to_string(),
            method: KlipperRequestMethod::GcodeRestart,
            params: None,
        }
    }

    fn gcode_firmware_restart(id: &str) -> KlipperRequest {
        KlipperRequest {
            id: id.to_string(),
            method: KlipperRequestMethod::GcodeFirmwareRestart,
            params: None,
        }
    }

    fn gcode_subscribe_output(id: &str) -> KlipperRequest {
        KlipperRequest {
            id: id.to_string(),
            method: KlipperRequestMethod::GcodeSubscribeOutput,
            params: Some(json!({
                "response_template": {
                    "source": "gcode"
                }
            })),
        }
    }
}

pub struct KlipperHardwareController {
    klipper_uds: UnixStream,
    variables: Arc<RwLock<HashMap<String, WatchStream<Value>>>>,
    request_sender: mpsc::Sender<KlipperRequestWithCallback>,
    request_receiver: mpsc::Receiver<KlipperRequestWithCallback>,
}

impl KlipperHardwareController {
    fn get_sender(&self) -> mpsc::Sender<KlipperRequestWithCallback> {
        self.request_sender.clone()
    }
    fn uds_reconnect(&self) -> () {

    }

}


pub struct KlipperUDSMonitor {
    klipper_uds: UnixStream,
    variables: Arc<RwLock<HashMap<String, WatchStream<Value>>>>,
    request_receiver: mpsc::Receiver<KlipperRequestWithCallback>,
    request_sender: mpsc::Sender<KlipperRequestWithCallback>,
    response_send_channels: Arc<RwLock<HashMap<String, oneshot::Sender<Value>>>>,

}

impl KlipperUDSMonitor {

    pub fn new(klipper_uds: UnixStream) -> KlipperUDSMonitor {
        let ( request_sender, request_receiver) = mpsc::channel::<KlipperRequestWithCallback>(100);
        KlipperUDSMonitor {
            klipper_uds: klipper_uds,
            variables: Arc::new(RwLock::new(HashMap::new())),
            request_receiver: request_receiver,
            request_sender: request_sender,
            response_send_channels: Arc::new(RwLock::new(HashMap::new()))
        }
    }

    pub async fn reconnect_uds(&mut self, new_stream: UnixStream) {
        self.klipper_uds = new_stream;
    }


    pub async fn send_request_with_callback(
        &self,
        request: &KlipperRequest,
        callback: oneshot::Sender<Value>) -> Result<(), io::Error>  {
        self.response_send_channels.write().await.insert(request.id.clone(), callback);

        self.send_request(&request).await
    }
    
    #[instrument(skip_all, level = "debug", fields(id = request.id), ret)]
    pub async fn send_request(&self, request: &KlipperRequest) -> Result<(), io::Error> {
        let mut request_bytes = serde_json::to_vec(&request)?;
        request_bytes.push(0x03);
        timeout(Duration::from_secs(10), async {
            loop {
                self.klipper_uds.writable().await?;

                match self.klipper_uds.try_write(&request_bytes) {
                    Ok(n) => {
                        tracing::debug!("wrote {} bytes to Klipper:\n{:#?}", n, request);
                        return Ok(());
                    }
                    Err(e) => match e.kind() {
                        std::io::ErrorKind::WouldBlock => {
                            continue;
                        }
                        _ => {
                            tracing::error!("Error encountered sending request to Klipper:\n{}", e);
                            return Err(e);
                        }
                    },
                }
            }
        })
        .await
        .map_err(|err| io::Error::new(io::ErrorKind::TimedOut, err))
        .flatten()
    }


    async fn read_request_channel(&mut self) -> Result<(), io::Error> {
        match self.request_receiver.try_recv()  {
            Ok(KlipperRequestWithCallback(request, Some(callback))) => self.send_request_with_callback(&request, callback).await,
            Ok(KlipperRequestWithCallback(request, None)) => self.send_request(&request).await,
            Err(Disconnected) => Err(io::Error::new(io::ErrorKind::BrokenPipe, "Request Receiver Closed.")),
            Err(Empty) => Ok(()),
        }
    }

    async fn read_response(&self, read_buf: &mut [u8]) -> Result<Vec<KlipperResponseObject>, io::Error> {
        
        match self.klipper_uds.try_read(read_buf) {
            Ok(0) => {
                tracing::info!("Read 0 bytes, which may indicate a closed connection");
                Err(io::Error::new(std::io::ErrorKind::BrokenPipe, "UDS Closed"))
            },
            Ok(n) => {
                tracing::debug!("Read {} bytes",n);
                
                let responses = read_buf
                .split(|&byte| byte == 0x03)
                .filter(|&data_piece| !data_piece.is_empty())
                .map(KlipperResponseObject::from_bytes);

                // Squash Klipper parsing errors.
                // The failed payload is already written to the log
                return Ok(responses
                .flat_map(|response_result| response_result.ok())
                .collect())

            },
            Err(e) => match e.kind() {
                std::io::ErrorKind::WouldBlock => {
                    Ok(vec![])
                }
                _ => {
                    tracing::error!("UDS Read Error:\n{}", e);
                    Err(e.into())
                }
            },
        }
    }

    async fn emit_response(&self, response: KlipperResponseObject) {
        
    }

    async fn run(mut self, cancellation_token: CancellationToken)-> Result<(),OdysseyError> {
        Ok(())
    }

    async fn run_reader(&self, cancellation_token: CancellationToken)-> Result<(),OdysseyError> {
        let mut interval = interval(Duration::from_millis(100));

        let mut read_buf: [u8; 1024] = [0; 1024];

        loop {
            if cancellation_token.is_cancelled() {
                tracing::info!("Shutting down KlipperUDS HardwareController");
                Ok(())
            }

            cancellation_token.run_until_cancelled(self.klipper_uds.readable()).await;

            let klipper_resps = self.read_response(& mut read_buf).await?;



            interval.tick().await;
        }
    }
}