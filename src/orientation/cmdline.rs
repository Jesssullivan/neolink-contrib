use clap::Parser;

/// On or off, for one image setting.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
}

impl Switch {
    pub fn on(self) -> bool {
        self == Switch::On
    }
}

/// The orientation command reads or sets the picture's flip and mirror in
/// the camera. With no option it only reads them.
#[derive(Parser, Debug)]
pub struct Opt {
    /// The name of the camera. Must be a name in the config
    pub camera: String,
    /// Turn the picture by 0 or 180 degrees: flip and mirror both off, or
    /// both on
    #[arg(long, value_parser = ["0", "180"], conflicts_with_all = ["flip", "mirror"])]
    pub rotate: Option<String>,
    /// Turn the picture upside down, or back
    #[arg(long, value_enum)]
    pub flip: Option<Switch>,
    /// Swap the picture left for right, or back
    #[arg(long, value_enum)]
    pub mirror: Option<Switch>,
}
