use anyhow::{anyhow, Result};
use clap::Parser;

fn onoff_parse(src: &str) -> Result<bool> {
    match src {
        "true" | "on" | "yes" => Ok(true),
        "false" | "off" | "no" => Ok(false),
        _ => Err(anyhow!(
            "Could not understand {}, check your input, should be true/false, on/off or yes/no",
            src
        )),
    }
}

/// The aitrack command reads or switches the camera's own auto tracking
#[derive(Parser, Debug)]
pub struct Opt {
    /// The name of the camera. Must be a name in the config
    pub camera: String,
    /// Switch auto tracking on or off. Leave it out to read the settings
    #[arg(value_parser = onoff_parse, action = clap::ArgAction::Set, name = "on|off")]
    pub on: Option<bool>,
    /// Comma separated classes to track, such as people or people,vehicle.
    /// Only with on or off
    #[arg(long = "type", value_delimiter = ',', requires = "on|off")]
    pub track_types: Option<Vec<String>>,
    /// Seconds to wait for each camera answer before giving up
    #[arg(long = "timeout", default_value_t = 10)]
    pub timeout_secs: u64,
}
