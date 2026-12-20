use optional_struct::*;
use poem_openapi::Object;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, error::Error, fmt::Debug, fs, io, sync::Arc};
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


#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(from = "&str", into="String")]
pub struct KlipperWatchString {
    object: String,
    field: Option<String>,
    value_path: String
}
impl KlipperWatchString {
    pub fn get_object(&self) -> &str {
        &self.object
    }
    pub fn get_field(&self) -> Option<&str> {
        self.field.as_deref()
    }
    pub fn get_path(&self) -> &str {
        &self.value_path
    }

    fn klipper_state_default() -> KlipperWatchString {
        "webhooks/state".into()
    }
    fn klipper_state_message_default() -> KlipperWatchString {
        "webhooks/state_message".into()
    }
    fn gcode_position_default() -> KlipperWatchString {
        "gcode_move/gcode_position/2".into()
    }
    fn curing_value_default() -> KlipperWatchString {
        "output_pin LEDPWM/value".into()
    }
}

impl From<&str> for KlipperWatchString {
    /// Parse a KlipperWatchString struct from the string format used in the config
    ///
    /// The KlipperWatchString is stored in the configuration file as a simple `/` separated
    /// String. The required first segment is the Klipper Status Reference Object being
    /// subscribed to, and the optional second segment is the field within that Object to
    /// subscribe to. Without a second segment, Klipper will notify us of all changes to any
    /// part of the object. The entire string, including any additional segments beyond the
    /// first two, is used as a JSON path to retrieve the desired object from the response
    /// payload.
    ///
    /// ```
    /// let result = KlipperWatchString::from("object/field/additional/path/for/json/retrieval");
    /// assert_eq!(result.object, "object");
    /// assert_eq!(result.field, Some("field"));
    /// assert_eq!(result.path, "object/field/additional/path/for/json/retrieval");
    /// ```
    fn from(watch_string: &str) -> Self {
        let watch_parts: Vec<&str> = watch_string.splitn(3, '/').collect();
        KlipperWatchString {
            object: watch_parts[0].to_string(),
            field: (if watch_parts.len()>1 {Some(watch_parts[1].to_string())} else {None}),
            value_path: watch_string.to_string()
        }
    }
}
impl Into<String> for KlipperWatchString {
    fn into(self) -> String {
        self.value_path
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(from = "HashMap<String,KlipperWatchString>", into="HashMap<String,KlipperWatchString>")]
pub struct KlipperStatusValues {
    #[serde(default = "KlipperWatchString::klipper_state_default")]
    pub klipper_state: KlipperWatchString,

    #[serde(default = "KlipperWatchString::klipper_state_message_default")]
    pub klipper_state_message: KlipperWatchString,
    
    #[serde(default =  "KlipperWatchString::gcode_position_default")]
    pub position: KlipperWatchString,

    #[serde(default ="KlipperWatchString::curing_value_default" )]
    pub curing: KlipperWatchString,

    #[serde(default = "HashMap::new")]
    pub peripheral: HashMap<String,KlipperWatchString>
}

impl Into<HashMap<String,KlipperWatchString>> for KlipperStatusValues {
    /// Convert A KlipperWatchString.
    ///
    /// The next lines present detailed documentation. Code blocks start with
    /// triple backquotes and have implicit `fn main()` inside
    /// and `extern crate <cratename>`. Assume we're testing a `playground` library
    /// crate or using the Playground's Test action:
    ///
    /// ```
    /// let result = playground::add(2, 3);
    /// assert_eq!(result, 5);
    /// ```
    fn into(self) -> HashMap<String,KlipperWatchString> {
        let mut serialized_map = self.peripheral.clone();
        if self.klipper_state != KlipperWatchString::klipper_state_default()  {
            serialized_map.insert("klipper_state".to_owned(), self.klipper_state);
        }
        if self.klipper_state_message != KlipperWatchString::klipper_state_message_default()  {
            serialized_map.insert("klipper_state_message".to_owned(), self.klipper_state_message);
        }
        if self.position != KlipperWatchString::gcode_position_default()  {
            serialized_map.insert("position".to_owned(), self.position);
        }
        if self.curing != KlipperWatchString::curing_value_default()  {
            serialized_map.insert("curing".to_owned(), self.curing);
        }
        serialized_map
    }
}
impl From<HashMap<String,KlipperWatchString>> for KlipperStatusValues {
    fn from(mut value: HashMap<String,KlipperWatchString>) -> Self {
        KlipperStatusValues {
            klipper_state: value.remove("klipper_state").unwrap_or(KlipperWatchString::klipper_state_default()),
            klipper_state_message: value.remove("klipper_state_message").unwrap_or(KlipperWatchString::klipper_state_message_default()),
            position: value.remove("position").unwrap_or(KlipperWatchString::gcode_position_default()),
            curing: value.remove("curing").unwrap_or(KlipperWatchString::curing_value_default()),
            peripheral: value,
        }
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
