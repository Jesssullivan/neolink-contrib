///
/// # Neolink Orientation
///
/// This module handles the orientation subcommand
///
/// The subcommand reads or sets the flip and mirror of the picture in the
/// camera, with messages 26 and 25. The camera turns the picture before it
/// encodes it, so every stream leaves the camera turned. After a set it reads
/// the settings again and prints what the camera reports.
///
/// # Usage
///
/// ```bash
/// # Print the flip, the mirror and the turn they give
/// neolink orientation --config=config.toml CameraName
/// # Turn the picture by 180 degrees: flip and mirror both on
/// neolink orientation --config=config.toml CameraName --rotate 180
/// # Set one of them
/// neolink orientation --config=config.toml CameraName --mirror off
/// ```
///
use anyhow::{Context, Result};
use neolink_core::bc_protocol::Orientation;

mod cmdline;

use crate::common::NeoReactor;
pub(crate) use cmdline::Opt;

/// The flip and mirror wanted by the options, `None` for each one not given.
fn wanted(opt: &Opt) -> (Option<bool>, Option<bool>) {
    match opt.rotate.as_deref() {
        Some(degrees) => {
            let o = degrees
                .parse::<u16>()
                .ok()
                .and_then(Orientation::from_rotation)
                .expect("clap allows 0 and 180 only");
            (Some(o.flip), Some(o.mirror))
        }
        None => (opt.flip.map(|s| s.on()), opt.mirror.map(|s| s.on())),
    }
}

/// One line: `flip 1 mirror 1 rotation 180`, or `rotation none` when only
/// one of the two is on.
fn line(o: &Orientation) -> String {
    let rotation = o
        .rotation()
        .map(|d| d.to_string())
        .unwrap_or_else(|| "none".to_string());
    format!(
        "flip {} mirror {} rotation {}",
        o.flip as u8, o.mirror as u8, rotation
    )
}

/// Entry point for the orientation subcommand
///
/// Opt is the command line options
pub(crate) async fn main(opt: Opt, reactor: NeoReactor) -> Result<()> {
    let camera = reactor.get(&opt.camera).await?;
    let (flip, mirror) = wanted(&opt);

    if flip.is_some() || mirror.is_some() {
        camera
            .run_task(|camera| {
                Box::pin(async move {
                    camera
                        .set_orientation(flip, mirror)
                        .await
                        .context("Could not set the camera's flip and mirror")
                        .map(|_| ())
                })
            })
            .await?;
    }

    let now = camera
        .run_task(|camera| {
            Box::pin(async move {
                camera
                    .get_orientation()
                    .await
                    .context("Could not read the camera's flip and mirror")
            })
        })
        .await?;
    println!("{}", line(&now));

    if let Some(f) = flip {
        anyhow::ensure!(now.flip == f, "the camera did not take the flip setting");
    }
    if let Some(m) = mirror {
        anyhow::ensure!(
            now.mirror == m,
            "the camera did not take the mirror setting"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmdline::{Command, Opt as Top};
    use clap::Parser;

    fn parse(args: &[&str]) -> Result<Opt, clap::Error> {
        let mut all = vec!["neolink", "orientation", "--config", "neolink.toml"];
        all.extend_from_slice(args);
        match Top::try_parse_from(all)?.cmd {
            Some(Command::Orientation(o)) => Ok(o),
            other => panic!("expected the orientation subcommand, got {:?}", other),
        }
    }

    #[test]
    fn no_option_only_reads() {
        let opt = parse(&["Garden"]).expect("parses");
        assert_eq!(opt.camera, "Garden");
        assert_eq!(wanted(&opt), (None, None));
    }

    #[test]
    fn rotate_sets_both() {
        assert_eq!(
            wanted(&parse(&["Garden", "--rotate", "180"]).unwrap()),
            (Some(true), Some(true))
        );
        assert_eq!(
            wanted(&parse(&["Garden", "--rotate", "0"]).unwrap()),
            (Some(false), Some(false))
        );
    }

    #[test]
    fn rotate_takes_0_or_180_only() {
        assert!(parse(&["Garden", "--rotate", "90"]).is_err());
    }

    #[test]
    fn rotate_does_not_go_with_flip_or_mirror() {
        assert!(parse(&["Garden", "--rotate", "180", "--flip", "on"]).is_err());
        assert!(parse(&["Garden", "--rotate", "0", "--mirror", "off"]).is_err());
    }

    #[test]
    fn flip_and_mirror_alone() {
        assert_eq!(
            wanted(&parse(&["Garden", "--mirror", "off"]).unwrap()),
            (None, Some(false))
        );
        assert_eq!(
            wanted(&parse(&["Garden", "--flip", "on", "--mirror", "on"]).unwrap()),
            (Some(true), Some(true))
        );
    }

    #[test]
    fn needs_a_camera() {
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn line_names_the_turn() {
        let both = Orientation {
            flip: true,
            mirror: true,
        };
        assert_eq!(line(&both), "flip 1 mirror 1 rotation 180");
        let one = Orientation {
            flip: false,
            mirror: true,
        };
        assert_eq!(line(&one), "flip 0 mirror 1 rotation none");
    }
}
