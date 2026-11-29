//! The camera's own auto tracking, read and written through its AI config.
//!
//! Message 299 reads `AiCfg` and message 300 writes it back. The read is in
//! the dissector notes. The write id and the order (read, change the wanted
//! fields, send the whole body back) are REPORTED by the Baichuan client in
//! reolink_aio. Neither has been run against a camera for this crate, so every
//! claim here about how a real camera answers is unproven.
use super::{BcCamera, Error, Result};
use crate::bc::{model::*, xml::*};

impl BcCamera {
    /// Read the [`AiCfg`] xml, which holds the camera's auto tracking settings.
    ///
    /// A camera without the feature is expected to answer with a code other
    /// than 200, which comes back as [`Error::CameraServiceUnavailable`].
    pub async fn get_ai_cfg(&self) -> Result<AiCfg> {
        let connection = self.get_connection();
        let msg_num = self.new_message_num();
        let mut sub_get = connection.subscribe(MSG_ID_GET_AI_CFG, msg_num).await?;
        let get = Bc {
            meta: BcMeta {
                msg_id: MSG_ID_GET_AI_CFG,
                channel_id: self.channel_id,
                msg_num,
                response_code: 0,
                stream_type: 0,
                class: 0x6414,
            },
            body: BcBody::ModernMsg(ModernMsg {
                extension: Some(Extension {
                    channel_id: Some(self.channel_id),
                    ..Default::default()
                }),
                payload: None,
            }),
        };

        sub_get.send(get).await?;
        let msg = sub_get.recv().await?;
        if msg.meta.response_code != 200 {
            return Err(Error::CameraServiceUnavailable {
                id: msg.meta.msg_id,
                code: msg.meta.response_code,
            });
        }

        if let BcBody::ModernMsg(ModernMsg {
            payload:
                Some(BcPayloads::BcXml(BcXml {
                    ai_cfg: Some(xml), ..
                })),
            ..
        }) = msg.body
        {
            Ok(xml)
        } else {
            Err(Error::UnintelligibleReply {
                reply: std::sync::Arc::new(Box::new(msg)),
                why: "Expected AiCfg xml but it was not recieved",
            })
        }
    }

    /// Write the [`AiCfg`] xml. Send back what [`BcCamera::get_ai_cfg`] read,
    /// with only the wanted fields changed.
    ///
    /// The camera must answer 200. A camera that sends no answer makes this
    /// wait until the caller's own timeout.
    pub async fn set_ai_cfg(&self, cfg: AiCfg) -> Result<()> {
        let connection = self.get_connection();
        let msg_num = self.new_message_num();
        let mut sub_set = connection.subscribe(MSG_ID_SET_AI_CFG, msg_num).await?;
        let set = Bc {
            meta: BcMeta {
                msg_id: MSG_ID_SET_AI_CFG,
                channel_id: self.channel_id,
                msg_num,
                response_code: 0,
                stream_type: 0,
                class: 0x6414,
            },
            body: BcBody::ModernMsg(ModernMsg {
                extension: Some(Extension {
                    channel_id: Some(self.channel_id),
                    ..Default::default()
                }),
                payload: Some(BcPayloads::BcXml(BcXml {
                    ai_cfg: Some(cfg),
                    ..Default::default()
                })),
            }),
        };

        sub_set.send(set).await?;
        let msg = sub_set.recv().await?;
        if let BcMeta {
            response_code: 200, ..
        } = msg.meta
        {
            Ok(())
        } else {
            Err(Error::UnintelligibleReply {
                reply: std::sync::Arc::new(Box::new(msg)),
                why: "The camera did not accept the AiCfg xml",
            })
        }
    }

    /// Switch the camera's own auto tracking on or off, and optionally set the
    /// classes it tracks, such as `["people"]` or `["people", "vehicle"]`.
    ///
    /// This reads the config, changes `smartTrack` and, when given,
    /// `smartTrackType`, writes the whole body back and reads it again. It
    /// returns the config read after the write, so the caller can check that
    /// the camera holds what was asked. A class that the camera's `detectType`
    /// does not list is refused before anything is written.
    pub async fn set_ai_tracking(&self, on: bool, track_types: Option<&[&str]>) -> Result<AiCfg> {
        let mut cfg = self.get_ai_cfg().await?;
        if cfg.smart_track.is_none() {
            return Err(Error::Other(
                "The camera's AiCfg has no smartTrack field, so it has no auto tracking to switch",
            ));
        }
        if let Some(types) = track_types {
            if types.is_empty() {
                return Err(Error::Other("At least one track type is needed"));
            }
            let detects = cfg.detect_types();
            if !detects.is_empty() && types.iter().any(|t| !detects.contains(t)) {
                return Err(Error::Other(
                    "A track type is not in the camera's detectType list",
                ));
            }
            cfg.smart_track_type = Some(types.join(","));
        }
        cfg.smart_track = Some(u8::from(on));
        self.set_ai_cfg(cfg).await?;
        self.get_ai_cfg().await
    }
}

#[cfg(test)]
mod tests {
    //! An in-process fake camera that keeps one AiCfg. No network and no
    //! real device. Every config value here is SYNTHETIC.
    use super::*;
    use crate::bc_protocol::test_util::FakeCamera;
    use std::sync::{Arc, Mutex};

    fn sample() -> AiCfg {
        AiCfg {
            version: "1.1".to_string(),
            channel_id: Some(0),
            smart_track: Some(0),
            smart_track_mode: Some(2),
            smart_track_mode_ability: Some(14),
            detect_type: Some("people,vehicle,dog_cat".to_string()),
            smart_track_type: Some("people".to_string()),
            smart_track_pt: Some(1),
            smart_track_object_stop_delay: Some(20),
            smart_track_object_disappear_delay: Some(10),
            cry_detect_ability: None,
            cry_detect_level: None,
        }
    }

    fn answer(request: &Bc, code: u16, cfg: Option<AiCfg>) -> Bc {
        Bc {
            meta: BcMeta {
                response_code: code,
                ..request.meta
            },
            body: BcBody::ModernMsg(ModernMsg {
                extension: None,
                payload: cfg.map(|c| {
                    BcPayloads::BcXml(BcXml {
                        ai_cfg: Some(c),
                        ..Default::default()
                    })
                }),
            }),
        }
    }

    /// A camera that stores the last AiCfg written and answers reads with it.
    async fn camera(
        start: Option<AiCfg>,
        write_code: u16,
    ) -> (
        FakeCamera,
        Arc<Mutex<Option<AiCfg>>>,
        Arc<Mutex<Vec<AiCfg>>>,
    ) {
        let held = Arc::new(Mutex::new(start));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let (h, w) = (held.clone(), writes.clone());
        let fake = FakeCamera::new(&[], move |req| match req.meta.msg_id {
            MSG_ID_GET_AI_CFG => match h.lock().unwrap().clone() {
                Some(cfg) => vec![answer(req, 200, Some(cfg))],
                None => vec![answer(req, 400, None)],
            },
            MSG_ID_SET_AI_CFG => {
                if let BcBody::ModernMsg(ModernMsg {
                    payload:
                        Some(BcPayloads::BcXml(BcXml {
                            ai_cfg: Some(cfg), ..
                        })),
                    ..
                }) = &req.body
                {
                    w.lock().unwrap().push(cfg.clone());
                    if write_code == 200 {
                        *h.lock().unwrap() = Some(cfg.clone());
                    }
                }
                vec![answer(req, write_code, None)]
            }
            _ => vec![answer(req, 400, None)],
        })
        .await
        .expect("fake camera");
        (fake, held, writes)
    }

    #[tokio::test]
    async fn get_ai_cfg_reads_message_299() {
        let (fake, _, _) = camera(Some(sample()), 200).await;
        let cfg = fake.camera.get_ai_cfg().await.unwrap();
        assert_eq!(cfg, sample());
        assert_eq!(fake.received_ids(), vec![MSG_ID_GET_AI_CFG]);
    }

    #[tokio::test]
    async fn get_ai_cfg_on_a_camera_without_it_is_unavailable() {
        let (fake, _, _) = camera(None, 200).await;
        let err = fake.camera.get_ai_cfg().await.unwrap_err();
        assert!(matches!(
            err,
            Error::CameraServiceUnavailable {
                id: MSG_ID_GET_AI_CFG,
                code: 400
            }
        ));
    }

    #[tokio::test]
    async fn set_ai_tracking_reads_writes_300_and_reads_back() {
        let (fake, held, writes) = camera(Some(sample()), 200).await;
        let after = fake
            .camera
            .set_ai_tracking(true, Some(&["people", "vehicle"]))
            .await
            .unwrap();
        assert!(after.tracking_on());
        assert_eq!(after.track_types(), vec!["people", "vehicle"]);
        assert_eq!(
            fake.received_ids(),
            vec![MSG_ID_GET_AI_CFG, MSG_ID_SET_AI_CFG, MSG_ID_GET_AI_CFG]
        );
        // The write carries every field it read, with only the two changed.
        let sent = writes.lock().unwrap()[0].clone();
        let mut want = sample();
        want.smart_track = Some(1);
        want.smart_track_type = Some("people,vehicle".to_string());
        assert_eq!(sent, want);
        assert_eq!(held.lock().unwrap().clone(), Some(want));
    }

    #[tokio::test]
    async fn set_ai_tracking_off_keeps_the_track_type() {
        let mut on = sample();
        on.smart_track = Some(1);
        let (fake, _, writes) = camera(Some(on), 200).await;
        let after = fake.camera.set_ai_tracking(false, None).await.unwrap();
        assert!(!after.tracking_on());
        assert_eq!(after.track_types(), vec!["people"]);
        assert_eq!(writes.lock().unwrap()[0].smart_track, Some(0));
    }

    #[tokio::test]
    async fn set_ai_tracking_refuses_a_class_the_camera_does_not_detect() {
        let (fake, _, writes) = camera(Some(sample()), 200).await;
        let err = fake
            .camera
            .set_ai_tracking(true, Some(&["package"]))
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Other(_)));
        assert!(writes.lock().unwrap().is_empty());
        assert_eq!(fake.received_ids(), vec![MSG_ID_GET_AI_CFG]);
    }

    #[tokio::test]
    async fn set_ai_tracking_refuses_a_config_without_smart_track() {
        let mut cfg = sample();
        cfg.smart_track = None;
        let (fake, _, writes) = camera(Some(cfg), 200).await;
        let err = fake.camera.set_ai_tracking(true, None).await.unwrap_err();
        assert!(matches!(err, Error::Other(_)));
        assert!(writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn set_ai_cfg_refused_by_the_camera_is_an_error() {
        let (fake, held, _) = camera(Some(sample()), 400).await;
        let err = fake.camera.set_ai_tracking(true, None).await.unwrap_err();
        assert!(matches!(err, Error::UnintelligibleReply { .. }));
        assert_eq!(held.lock().unwrap().clone(), Some(sample()));
    }
}
