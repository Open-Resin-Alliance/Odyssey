use std::{collections::HashMap, fmt::Display, sync::Arc, time::Duration};

use async_trait::async_trait;
use poem_openapi::Enum;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{from_value, json, Value};
use tokio::{io::{self, Interest}, join, net::UnixStream, sync::{RwLock, mpsc::{self, error::TryRecvError::{Disconnected, Empty}}, oneshot, watch}, task, time::{interval, timeout}};
use tokio_stream::{StreamExt, wrappers::WatchStream};
use tokio_util::sync::CancellationToken;
use tracing::instrument;

use crate::{configuration::KlipperUDSConfig, error::OdysseyError, hardware_control::{HardwareControl, HardwareState, HardwareStatusEnum}};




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
        source: &str,
        objects: &HashMap<String, Option<Vec<String>>>,
    ) -> KlipperRequest {
        KlipperRequest {
            id: source.to_string(),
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

pub struct HardwareStateWatch {
    pub status: WatchStream<HardwareStatusEnum>,
    pub status_message: WatchStream<String>,
    pub z: WatchStream<f64>,
    pub curing: WatchStream<bool>,
    pub peripheral: WatchStream<HashMap<String, String>>
}
impl HardwareStateWatch {
    /*async fn get_status(&self) -> HardwareState{
        HardwareState {
            status: self.status.next().await.unwrap(),
            status_message: self.status_message.next().await.unwrap(),
            z: self.z.next().await.unwrap(),
            curing: self.curing.next().await.unwrap(),
            peripheral: self.peripheral.next().await.unwrap()
        }
    }*/
}



#[derive(Clone)]
pub struct KlipperStateWatch  {
    sender: watch::Sender<Value>,
    path: String,
    objects: HashMap<String, Option<Vec<String>>>, 
}

impl KlipperStateWatch {
    pub fn new(path: &str, objects: &HashMap<String,Option<Vec<String>>>) -> KlipperStateWatch {
        let (sender, _) = watch::channel(Value::Null);
        KlipperStateWatch { sender, path: path.to_string(), objects: objects.clone()}
    }
}


pub struct KlipperHardwareController {
    pub config: KlipperUDSConfig,
    klipper_uds: Option<KlipperUDSMonitor>,
    variables: Arc<RwLock<HashMap<String, WatchStream<Value>>>>,
    request_sender: mpsc::Sender<KlipperRequestWithCallback>,
    request_receiver: mpsc::Receiver<KlipperRequestWithCallback>,
    state_watches: Arc<RwLock<HashMap<String, KlipperStateWatch>>>
}

impl KlipperHardwareController {
    pub fn new(config: &KlipperUDSConfig, uds_stream: Option<UnixStream>) -> KlipperHardwareController {
        let mut hardware_status_strings = vec!["webhooks/state", "webhooks/state_message", "gcode_move/gcode_position/2", "output_pin LEDPWM/value"];
        
        let hardware_watch: HashMap<String, Option<Vec<String>>> = hardware_status_strings.iter_mut()
        .fold(HashMap::new(), |mut map, watch_string|  {
            let watch_string_parts: Vec<&str> = watch_string.split('/').collect();
            match map.get_mut(watch_string_parts[0]) {
                Some(Some(val)) => {
                    val.push(watch_string.to_string());
                },
                Some(None) => {

                },
                None => {
                    if watch_string_parts.len()>1  {
                        map.insert(watch_string_parts[0].to_string(), Some(vec![watch_string.to_string()]));
                    }
                    else {
                        map.insert(watch_string_parts[0].to_string(), None);
                    }
                }
            };
            map
        });

        KlipperHardwareController {
            config: config.clone(),
            klipper_uds: uds_stream.map(|uds|KlipperUDSMonitor::new(uds)),
            variables: todo!(),
            request_sender: todo!(),
            request_receiver: todo!(),
            state_watches: todo!(),
            
        }
    }
    fn get_sender(&self) -> mpsc::Sender<KlipperRequestWithCallback> {
        self.request_sender.clone()
    }

    async fn uds_reconnect(&mut self) -> Result<(), OdysseyError> {
        self.klipper_uds = Some(KlipperHardwareController::new_uds_monitor(self.config.connection_path.clone()).await?);
        Ok(())
    }

    async fn new_uds_monitor(connection_path: String) -> Result<KlipperUDSMonitor, OdysseyError> {
        let uds = UnixStream::connect(connection_path).await?;

        Ok(KlipperUDSMonitor::new(
            uds
        ))
    }

    //async fn register_status

}

#[async_trait]
impl HardwareControl for KlipperHardwareController {
    async fn is_ready(&self) -> Result<bool, OdysseyError> {
        Ok(match &self.klipper_uds {
            Some(uds) => {
                match uds.get_state("klipper_state").await {
                    Some(state_watch) => {
                        if let Ok(HardwareStatusEnum::Ready) = from_value::<HardwareStatusEnum>(state_watch.borrow().clone()) {
                            true
                        }
                        else {
                            false
                        }
                    },
                    None => {
                        tracing::warn!("Klipper State Watch not Registered!!");
                        false
                    },
                }
            },
            None => {
                tracing::warn!("UDS Connection not yet open!");
                false
            },
        })
    }


    async fn initialize(&self) -> Result<(), OdysseyError> {
        /*self.uds_reconnect().await?;
        match self.klipper_uds {
            Some(klipper_uds) => {

            },
            None => {

            }
        }*/

        Ok(())


    }
    async fn home(&self) -> Result<HardwareState, OdysseyError> {
        todo!()
    }
    async fn manual_command(&self, command: String) -> Result<String, OdysseyError> {

        todo!()
    }
    async fn start_print(&self) -> Result<HardwareState, OdysseyError> {

        todo!()
    }
    async fn end_print(&self) -> Result<HardwareState, OdysseyError> {

        todo!()
    }
    async fn move_z(
        &self,
        z_microns: u32,
        speed: f64,
        manual: bool,
    ) -> Result<HardwareState, OdysseyError> {

        todo!()
    }
    async fn start_layer(&self, layer: usize) -> Result<HardwareState, OdysseyError> {

        todo!()
    }
    async fn start_curing(&self) -> Result<HardwareState, OdysseyError> {

        todo!()
    }
    async fn stop_curing(&self) -> Result<HardwareState, OdysseyError> {

        todo!()
    }
    async fn boot(&self) -> Result<HardwareState, OdysseyError> {

        todo!()
    }
    async fn shutdown(&self) -> Result<(), OdysseyError> {

        todo!()
    }
    fn get_hardware_state(&self) -> HardwareState {

        todo!()
    }
    fn get_hardware_state_receiver(&self) -> watch::Receiver<HardwareState> {

        todo!()
    }
    // TODO: Implement variables as streams, using tokio::watchStream for configured interaction variables,
    // and basic repeat/repeat_with streams for simpler variables. Allows single access pattern to cover
    // all of our bases
    async fn add_state_variable(&self, variable: &str, value: String) {

        todo!()
    }
    async fn remove_state_variable(&self, variable: &str) {

        todo!()
    }
    async fn clear_state_variables(&self) {

        todo!()
    }
    async fn run(self, cancellation_token: CancellationToken) -> Result<(), OdysseyError> {

        todo!()
    }
}


pub struct KlipperUDSMonitor {
    klipper_uds: UnixStream,
    pub variables: Arc<RwLock<HashMap<String, WatchStream<Value>>>>,
    request_receiver: mpsc::Receiver<KlipperRequestWithCallback>,
    pub request_sender: mpsc::Sender<KlipperRequestWithCallback>,
    response_send_channels: Arc<RwLock<HashMap<String, oneshot::Sender<Value>>>>,
    state_watches: Arc<RwLock<HashMap<String, KlipperStateWatch>>>

}

impl KlipperUDSMonitor {

    pub fn new(klipper_uds: UnixStream) -> KlipperUDSMonitor {
        let ( request_sender, request_receiver) = mpsc::channel::<KlipperRequestWithCallback>(100);
        KlipperUDSMonitor {
            klipper_uds: klipper_uds,
            variables: Arc::new(RwLock::new(HashMap::new())),
            request_receiver: request_receiver,
            request_sender: request_sender,
            response_send_channels: Arc::new(RwLock::new(HashMap::new())),
            state_watches: Arc::new(RwLock::new(HashMap::new()))
        }
    }

    pub async fn reconnect_uds(&mut self, new_stream: UnixStream) {
        self.klipper_uds = new_stream;
    }

    pub async fn register_state_watch(&self, source: &str, state_watch: KlipperStateWatch) -> Result<(),io::Error> {
        let mut state_watches = self.state_watches.write().await;

        match state_watches.insert(source.to_string(), state_watch.clone()) {
            Some(old_state_watch) => {
                tracing::warn!("State Watch {} is already registered. Re-registering...", source);

                if old_state_watch.path != state_watch.path  {
                    tracing::warn!("\tPath changed from {} to {}", old_state_watch.path, state_watch.path);
                }
                if old_state_watch.objects != state_watch.objects  {
                    tracing::warn!("\tObjects changed from {:?} to {:?}", old_state_watch.objects, state_watch.objects);
                }
                if !old_state_watch.sender.same_channel(&state_watch.sender)  {
                    tracing::warn!("\tWatch channel replaced");
                }

            }
            None=>()
        }
        self.send_request(&KlipperRequest::objects_subscribe(source, &state_watch.objects)).await



    }

    pub async fn get_state(&self, source: &str) -> Option<watch::Receiver<Value>> {
        self.state_watches.read().await.get(source).map(|ksw|ksw.sender.subscribe())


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

    async fn read_response(klipper_uds: &UnixStream, read_buf: &mut [u8]) -> Result<Vec<KlipperResponseObject>, io::Error> {
        
        match klipper_uds.try_read(read_buf) {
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

    async fn process_klipper_response(&self, response: KlipperResponseObject) -> Result<(),io::Error> {
        if let Some(id) = response.id {
            self.emit_result(&id, response.result.as_ref()).await?;
            self.handle_state(&id, response.result.as_ref()).await?;
        }

        if let Some(source) = response.source {
            self.handle_state(&source, response.params.as_ref()).await?;
        }
        Ok(())
    }

    async fn handle_state(&self, source: &str, params: Option<&Value>) -> Result<(),io::Error> {
        if self.state_watches.read().await.get(source).is_some() {
            match self.state_watches.write().await.get(source) {
                Some(state_watch) => {
                    match params
                        .unwrap_or(&Value::Null)
                        .pointer(&state_watch.path) {
                            Some(value) => {
                                let old_value = state_watch.sender.send_replace(value.clone());
                                tracing::trace!("Updated {} state value from {} to {}", source, value, old_value);
                            }
                            None => {
                                tracing::trace!("Klipper Response received for {}, but no value found at {}", source, state_watch.path);
                            },
                        };
                }
                None => {
                    tracing::trace!("No state watch configured for {}", source);
                },
            }
        }
        Ok(())

    }

    #[instrument(skip_all, level = "debug", ret)]
    async fn emit_result(&self, id: &str, result: Option<&Value>) -> Result<(),io::Error> {
        // Check for response channel via read lock, before getting write lock to remove and send
        if self.response_send_channels.read().await.get(id).is_some() {
            match self.response_send_channels.write().await.remove(id) {
                Some(channel) => {
                    match channel.send(result.cloned().unwrap_or(Value::Null)) {
                        Ok(_) => tracing::debug!("Emmitted Klipper Response for {}", id),
                        Err(_) => tracing::warn!("Failed to emit Klipper Response for {}--Receiver has been closed", id),
                    }
                }
                None => (),
            }
        }
        Ok(())
    }

    async fn run(&self, cancellation_token: CancellationToken)-> Result<(),OdysseyError> {

        let mut interval = interval(Duration::from_millis(100));


        let mut read_buf: [u8; 1024] = [0; 1024];

        loop {
            if cancellation_token.is_cancelled() {
                tracing::info!("Shutting down KlipperUDS HardwareController");
                return Ok(());
            }

            let ready = match cancellation_token.run_until_cancelled(self.klipper_uds.ready(Interest::READABLE | Interest::WRITABLE)).await {
                Some(ready_result) =>ready_result?,
                None => continue,
            };

            if ready.is_readable()  {
                
                let klipper_resps = KlipperUDSMonitor::read_response(&self.klipper_uds,& mut read_buf).await?;
                for resp in klipper_resps {
                    self.process_klipper_response(resp).await;
                }
            }

            if ready.is_writable()  {

                continue;
            }


            interval.tick().await;
        }
    }

}