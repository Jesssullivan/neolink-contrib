///
/// # Neolink AI tracking
///
/// This module handles the aitrack subcommand. It reads or switches the
/// camera's own auto tracking through the AI config, messages 299 and 300.
///
/// # Usage
///
/// ```bash
/// # Read the support flag and the AI config, waiting at most 10 seconds
/// # for each answer (--timeout to change it)
/// neolink aitrack --config=config.toml CameraName
/// # Switch tracking on for people
/// neolink aitrack --config=config.toml CameraName on --type people
/// # Switch it off
/// neolink aitrack --config=config.toml CameraName off
/// ```
///
use anyhow::{Context, Result};

mod cmdline;

use crate::common::NeoReactor;
pub(crate) use cmdline::Opt;

fn to_xml<T: serde::Serialize>(value: &T) -> String {
    let mut buf = String::new();
    quick_xml::se::to_writer(&mut buf, value).expect("Should Ser the struct");
    buf
}

/// Wait at most `secs` for `fut`.
async fn within<T>(
    secs: u64,
    what: &str,
    fut: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(std::time::Duration::from_secs(secs), fut)
        .await
        .map_err(|_| {
            anyhow::anyhow!("The camera did not answer {} within {} seconds", what, secs)
        })?
}

/// Entry point for the aitrack subcommand
///
/// Opt is the command line options. A switch prints the body read before
/// the write and the body read after it, each on a line of its own.
pub(crate) async fn main(opt: Opt, reactor: NeoReactor) -> Result<()> {
    let camera = reactor.get(&opt.camera).await?;
    let secs = opt.timeout_secs;

    if let Some(on) = opt.on {
        let before = within(
            secs,
            "the AiCfg read",
            camera.run_task(|cam| {
                Box::pin(async move {
                    cam.get_ai_cfg()
                        .await
                        .context("Unable to get the camera's AiCfg xml")
                })
            }),
        )
        .await?;
        println!("before: {}", to_xml(&before));
        let types = opt.track_types.clone();
        let cfg = within(
            secs,
            "the AiCfg write",
            camera.run_task(|cam| {
                let types = types.clone();
                Box::pin(async move {
                    let refs: Option<Vec<&str>> = types
                        .as_ref()
                        .map(|t| t.iter().map(String::as_str).collect());
                    cam.set_ai_tracking(on, refs.as_deref())
                        .await
                        .context("Unable to set the camera's auto tracking")
                })
            }),
        )
        .await?;
        println!("after: {}", to_xml(&cfg));
        if cfg.tracking_on() != on {
            anyhow::bail!(
                "The camera accepted the write but reads back smartTrack {:?}",
                cfg.smart_track
            );
        }
    } else {
        let support = within(
            secs,
            "the Support read",
            camera.run_task(|cam| {
                Box::pin(async move {
                    cam.get_support()
                        .await
                        .context("Unable to get the camera's Support xml")
                })
            }),
        )
        .await?;
        for item in &support.items {
            println!(
                "support chnID={} aitype={} auto_track_bit={} autoPt={}",
                item.chn_id,
                item.ai_type
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "absent".to_string()),
                item.reports_auto_track()
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "absent".to_string()),
                item.auto_pt
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "absent".to_string()),
            );
        }
        let cfg = within(
            secs,
            "the AiCfg read",
            camera.run_task(|cam| {
                Box::pin(async move {
                    cam.get_ai_cfg()
                        .await
                        .context("Unable to get the camera's AiCfg xml")
                })
            }),
        )
        .await?;
        println!("{}", to_xml(&cfg));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::cmdline::{Command, Opt};
    use clap::Parser;

    #[test]
    fn aitrack_subcommand_reads_by_default() {
        let opt = Opt::try_parse_from(["neolink", "aitrack", "--config", "n.toml", "Yard"])
            .expect("aitrack parses");
        match opt.cmd {
            Some(Command::Aitrack(a)) => {
                assert_eq!(a.camera, "Yard");
                assert_eq!(a.on, None);
                assert_eq!(a.track_types, None);
                assert_eq!(a.timeout_secs, 10);
            }
            other => panic!("expected the aitrack subcommand, got {:?}", other),
        }
    }

    #[test]
    fn aitrack_subcommand_switches_with_types() {
        let opt = Opt::try_parse_from([
            "neolink",
            "aitrack",
            "--config",
            "n.toml",
            "Yard",
            "on",
            "--type",
            "people,vehicle",
        ])
        .expect("aitrack parses");
        match opt.cmd {
            Some(Command::Aitrack(a)) => {
                assert_eq!(a.on, Some(true));
                assert_eq!(
                    a.track_types,
                    Some(vec!["people".to_string(), "vehicle".to_string()])
                );
            }
            other => panic!("expected the aitrack subcommand, got {:?}", other),
        }
    }

    #[test]
    fn aitrack_takes_a_timeout() {
        let opt = Opt::try_parse_from([
            "neolink",
            "aitrack",
            "--config",
            "n.toml",
            "Yard",
            "--timeout",
            "3",
        ])
        .expect("aitrack parses");
        match opt.cmd {
            Some(Command::Aitrack(a)) => assert_eq!(a.timeout_secs, 3),
            other => panic!("expected the aitrack subcommand, got {:?}", other),
        }
    }

    #[test]
    fn aitrack_type_needs_on_or_off() {
        assert!(Opt::try_parse_from([
            "neolink", "aitrack", "--config", "n.toml", "Yard", "--type", "people"
        ])
        .is_err());
    }
}
