use optional_struct::*;
use poem_openapi::{NewType, Object};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::{HashMap, hash_map::Entry}, error::Error, fmt::Debug, fs, io, ops::{Deref, DerefMut}, sync::Arc};
use tokio::sync::RwLock;

use crate::error::OdysseyError;

#[optional_struct(UpdatePrinterConfig)]
#[derive(Clone, Debug, Serialize, Deserialize, Object)]
pub struct PrinterConfig {
    pub max_z: f64,
    pub default_lift: f64,
    pub default_up_speed: f64,
    pub default_down_speed: f64,
    pub default_wait_before_exposure: f64,
    pub default_wait_after_exposure: f64,
    pub pause_lift: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Object)]
pub struct PixelFormat {
    pub bit_depth: Vec<u8>,
    #[serde(default)]
    pub left_pad_bits: u8,
    #[serde(default)]
    pub right_pad_bits: u8,
    #[serde(default)]
    pub invert_byte_order: bool,
}

#[optional_struct(UpdateDisplayConfig)]
#[derive(Clone, Debug, Serialize, Deserialize, Object)]
pub struct DisplayConfig {
    pub frame_buffer: String,
    pub screen_width: u32,
    pub screen_height: u32,
    pub pixel_format: PixelFormat,
}

#[optional_struct(UpdateGcodeConfig)]
#[derive(Clone, Debug, Serialize, Deserialize, Object)]
pub struct GcodeConfig {
    pub boot: String,
    pub shutdown: String,
    pub home_command: String,
    pub move_command: String,
    pub manual_move_command: Option<String>,
    pub print_start: String,
    pub print_end: String,
    pub layer_start: String,
    pub cure_start: String,
    pub cure_end: String,
    pub move_sync: String,
    pub move_timeout: u64,
    pub status_check: String,
    pub status_desired: String,
}


#[derive(Clone, Debug, Serialize, Deserialize, PartialEq,Object)]
#[serde(from = "&str", into="String")]
pub struct KlipperStatusReference {
    object: String,
    field: Option<String>,
    value_path: String
}
impl KlipperStatusReference {
    pub fn get_object(&self) -> &str {
        &self.object
    }
    pub fn get_field(&self) -> Option<&str> {
        self.field.as_deref()
    }
    pub fn get_path(&self) -> &str {
        &self.value_path
    }

    /// Return the JSON blob used to subscribe to this KlipperStatusReference
    /// 
    /// See [`KlipperRequest::objects_subscribe`](odyssey::hardware_control::klipper2::KlipperRequest::objects_subscribe)
    /// 
    pub fn get_subscription_json(&self) -> Value {
        json!({
            self.get_object(): [self.get_field()]
        })

    }

    /// Return the JSON blob used to subscribe to all of the status_references at once
    /// 
    /// This function groups the KlipperStatusReferences by their `object`, building a
    /// Vec of all fields on that object to subscribe to. A missing field specification
    /// corresponds to a reference to the full object reference, specified by None (null)
    /// in place of the Vec. Since the full object is already being subscribed to, all
    /// field specifications on the same object are ignored.
    /// 
    /// See [`KlipperRequest::objects_subscribe`](odyssey::hardware_control::klipper2::KlipperRequest::objects_subscribe)
    /// for more information on the request shape.
    /// 
    fn get_multi_subscription_json(status_references: Vec<KlipperStatusReference>) -> Value {

        let hardware_watch: HashMap<&str, Option<Vec<&str>>> = status_references.iter()
            .fold(HashMap::new(), |mut map, status_reference| {
                match status_reference.get_field() {
                    Some(field) => {
                        match map.get_mut(status_reference.get_object()) {
                            Some(None) => (),
                            Some(Some(field_vec)) => {
                                field_vec.push(field);
                            },
                            None => {
                                map.insert(status_reference.get_object(), Some(vec![field]));
                            }
                        }

                    },
                    None => {
                        map.insert(status_reference.get_object(), None);
                    }
                }
                map
            });
        
        json!(hardware_watch)
        
    }

    const STATE_KEY: &str = "state";
    fn state_default() -> KlipperStatusReference {
        "webhooks/state".into()
    }
    const STATE_MESSAGE_KEY: &str = "state_message";
    fn state_message_default() -> KlipperStatusReference {
        "webhooks/state_message".into()
    }
    const Z_POSITION: &str = "z_position";
    fn z_position_default() -> KlipperStatusReference {
        "gcode_move/gcode_position/2".into()
    }
    const CURING_VALUE: &str = "curing_value";
    fn curing_value_default() -> KlipperStatusReference {
        "output_pin LEDPWM/value".into()
    }
}

impl From<&str> for KlipperStatusReference {
    /// Parse a KlipperStatusReference struct from the string format used in the config
    ///
    /// The KlipperStatusReference is stored in the configuration file as a simple `/` separated
    /// String. The required first segment is the Klipper Status Reference Object being
    /// subscribed to, and the optional second segment is the field within that Object to
    /// subscribe to. Without a second segment, Klipper will notify us of all changes to any
    /// part of the object. The entire string, including any additional segments beyond the
    /// first two, is used as a JSON path to retrieve the desired object from the response
    /// payload.
    ///
    /// # Examples
    /// 
    /// ```
    /// use odyssey::configuration::KlipperStatusReference;
    /// let result = KlipperStatusReference::from("object/field/additional/path/for/json/retrieval");
    /// assert_eq!(result.get_object(), "object");
    /// assert_eq!(result.get_field(), Some("field"));
    /// assert_eq!(result.get_path(), "object/field/additional/path/for/json/retrieval");
    /// ```
    fn from(watch_string: &str) -> Self {
        let watch_parts: Vec<&str> = watch_string.splitn(3, '/').collect();
        KlipperStatusReference {
            object: watch_parts[0].to_string(),
            field: (if watch_parts.len()>1 {Some(watch_parts[1].to_string())} else {None}),
            value_path: watch_string.to_string()
        }
    }
}
impl Into<String> for KlipperStatusReference {
    fn into(self) -> String {
        self.value_path
    }
}


#[derive(Clone, Debug, Serialize, Deserialize, NewType, PartialEq)]
#[serde(from = "HashMap<String,KlipperStatusReference>", into="HashMap<String,KlipperStatusReference>")]
#[oai(from_multipart=false,to_header=false,from_parameter=false)]
struct KlipperStatusRefs(HashMap<String,KlipperStatusReference>);

impl Deref for KlipperStatusRefs {
    type Target = HashMap<String,KlipperStatusReference>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
    
}
impl DerefMut for KlipperStatusRefs {
    

    fn deref_mut(&mut self) -> &mut HashMap<String,KlipperStatusReference> {
        &mut self.0
    }
}

impl From<HashMap<String,KlipperStatusReference>> for KlipperStatusRefs {
    fn from(mut value: HashMap<String,KlipperStatusReference>) -> Self {
        value.entry(KlipperStatusReference::STATE_KEY.to_owned()).or_insert(KlipperStatusReference::state_default());
        value.entry(KlipperStatusReference::STATE_MESSAGE_KEY.to_owned()).or_insert(KlipperStatusReference::state_message_default());
        value.entry(KlipperStatusReference::Z_POSITION.to_owned()).or_insert(KlipperStatusReference::z_position_default());
        value.entry(KlipperStatusReference::CURING_VALUE.to_owned()).or_insert(KlipperStatusReference::curing_value_default());
        KlipperStatusRefs(value)
    }
}

impl Into<HashMap<String,KlipperStatusReference>> for KlipperStatusRefs {
    /// Convert KlipperStatusSubscriptions into a String->String Map for serializing
    ///
    /// Constructs a map of keys to KlipperStatusReferences (which then serialize as Strings),
    /// including the required StatusReferences if their values are different from their
    /// defaults.
    ///
    fn into(mut self) -> HashMap<String,KlipperStatusReference> {
        match self.entry(KlipperStatusReference::STATE_KEY.to_owned()) {
            Entry::Occupied(e) => {
                if *e.get() == KlipperStatusReference::state_default() {
                    e.remove();
                }
            },
            _ => ()
        }
        self.0
    }
}


#[optional_struct(UpdateKlipperUDSConfig)]
#[derive(Clone, Debug, Serialize, Deserialize, Object)]
pub struct KlipperUDSConfig {
    pub connection_path: String,
    pub boot: String,
    pub shutdown: String,
    pub home_command: String,
    pub move_command: String,
    pub manual_move_command: Option<String>,
    pub print_start: String,
    pub print_end: String,
    pub layer_start: String,
    pub cure_start: String,
    pub cure_end: String,
    pub curing_device: Option<String>,
    pub status_refs: KlipperStatusRefs
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Object)]
pub struct FileDirectory {
    pub label: String,
    pub description: Option<String>,
    pub path: String,
}

#[optional_struct(UpdateApiConfig)]
#[derive(Clone, Debug, Serialize, Deserialize, Object)]
pub struct ApiConfig {
    pub file_dirs: Vec<FileDirectory>,
    pub port: u16,
    pub enable_docs: Option<bool>,
}

impl ApiConfig {
    pub fn get_file_dir(&self, label: &Option<String>) -> Result<&FileDirectory, OdysseyError> {
        match label {
            Some(label) => self
                .file_dirs
                .iter()
                .find(|upload_dir| upload_dir.label.eq_ignore_ascii_case(label))
                .ok_or(OdysseyError::file_error(
                    format!("No upload directory configured for {label}").into(),
                    404,
                )),
            None => self.get_default_file_dir(),
        }
    }

    pub fn get_default_file_dir(&self) -> Result<&FileDirectory, OdysseyError> {
        self.file_dirs.first().ok_or(OdysseyError::file_error(
            "No upload directories configured".into(),
            404,
        ))
    }

    pub fn get_file_dirs(&self) -> Result<&Vec<FileDirectory>, OdysseyError> {
        Ok(&self.file_dirs)
    }
}

impl Default for ApiConfig {
    fn default() -> ApiConfig {
        ApiConfig {
            file_dirs: vec![FileDirectory {
                label: "Uploads".to_string(),
                description: None,
                path: "uploads".to_string(),
            }],
            port: 12357,
            enable_docs: Some(false),
        }
    }
}

#[optional_struct(UpdateConfiguration)]
#[derive(Clone, Debug, Serialize, Deserialize, Object)]
pub struct Configuration {
    #[optional_wrap]
    #[optional_rename(UpdatePrinterConfig)]
    pub printer: PrinterConfig,

    #[optional_wrap]
    #[optional_rename(UpdateKlipperUDSConfig)]
    pub klipper_uds: KlipperUDSConfig,

    #[optional_wrap]
    #[optional_rename(UpdateApiConfig)]
    pub api: ApiConfig,

    #[optional_wrap]
    #[optional_rename(UpdateDisplayConfig)]
    pub display: DisplayConfig,

    #[serde(skip_serializing)]
    pub config_file: Option<String>,
}

impl Configuration {
    pub fn from_file(config_file: String) -> Result<Self, Box<dyn Error>> {
        let mut config: Configuration =
            serde_yaml::from_reader(io::BufReader::new(fs::File::open(&config_file)?))?;
        config.config_file = Some(config_file);

        Ok(config)
    }

    pub fn overwrite_file(config: &Configuration) -> Result<(), Box<dyn Error + Send + Sync>> {
        if let Some(config_file) = &config.config_file.clone() {
            Configuration::write_to_file(config_file, config)
        } else {
            log::error!("Config destination unknown, unable to save changes");
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "config_file not set on Configuration struct",
            )
            .into())
        }
    }
    pub fn write_to_file(
        config_file: &String,
        config: &Configuration,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let content = serde_yaml::to_string(&config).unwrap();

        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)?
            .as_secs();

        log::info!("Writing config to {}", config_file);

        if fs::exists(config_file)? {
            let old_config = format!("{}.{}.old", config_file, timestamp);
            log::info!("Moving existing config file to {}", old_config);
            fs::rename(config_file, old_config).map_err(|err| {
                io::Error::new(
                    err.kind(),
                    format!("Unable to backup existing config file {:?}", err),
                )
            })?;
        }

        fs::write(config_file, content)?;

        Ok(())
    }
}

pub type LockedConfig = Arc<RwLock<Configuration>>;
