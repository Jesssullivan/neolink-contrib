//! The camera's own auto tracking, read and written through its AI config.
//!
//! Message 299 reads `AiCfg` and message 300 writes it back. The read is in
//! the dissector notes. The write id and the order (read, change the wanted
//! fields, send the whole body back) are REPORTED by reolink_aio, the
//! Baichuan client by starkillerOG, under the MIT licence. Neither write has
//! been run against a camera for this crate, so every claim here about how
//! a real camera answers a write is unproven.
//!
//! A write goes out only as the body a read gave, with only `smartTrack`
//! and `smartTrackType` changed, on the session's own channel, and only
//! when the read holds no element this crate cannot write back. An on also
//! needs a tracking ability. The read after it must equal the body sent in
//! every field the camera does not own.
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

    /// Write the [`AiCfg`] xml. Only [`BcCamera::set_ai_tracking`] calls it,
    /// with the body a read gave and only the wanted fields changed. A body
    /// for another channel than the session's, or for none, is refused.
    ///
    /// The camera must answer 200. A camera that sends no answer makes this
    /// wait until the caller's own timeout.
    ///
    /// Callers must serialise calls per camera: the read, edit and write is
    /// not atomic, so two at once can each write a body the other changed.
    pub(crate) async fn set_ai_cfg(&self, cfg: AiCfg) -> Result<()> {
        if cfg.channel_id != Some(self.channel_id) {
            return Err(Error::AiCfgChannelMismatch {
                sent: cfg.channel_id,
                session: self.channel_id,
            });
        }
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
    /// `smartTrackType`, writes the whole body back and reads it again.
    ///
    /// | Refused before any write | Error |
    /// |---|---|
    /// | the first read fails | the read's error, such as [`Error::CameraServiceUnavailable`] |
    /// | no `smartTrack` field | [`Error::AiTrackingUnsupported`] |
    /// | an on, with `smartTrackModeAbility` absent or zero | [`Error::AiTrackingUnsupported`] |
    /// | an off, with `smartTrackModeAbility` absent or zero and `smartTrack` already 0 | [`Error::AiTrackingUnsupported`] |
    /// | a class the camera's `detectType` does not list | [`Error::Other`] |
    /// | the read holds an element or attribute [`AiCfg`] does not name | [`Error::AiCfgUnknownFields`] |
    ///
    /// [`Error::AiTrackingUnsupported`] means there is no tracking to switch
    /// off, so nothing is owed. An off with no ability but `smartTrack` not 0
    /// is written, since the camera says it tracks.
    ///
    /// The read after the write must equal the body sent in every field
    /// but the read-only ones, `smartTrackModeAbility`, `detectType` and
    /// `cryDetectAbility`. Any other difference is
    /// [`Error::AiCfgReadBackDrift`], naming the first field. A failing read
    /// after the write is that read's error. On success it returns that read.
    ///
    /// Which field switches tracking on a given firmware is unproven until a
    /// bench capture. This writes `smartTrack`. reolink_aio reports that older
    /// firmware uses `smartTrackMode` 0 and 1 as the switch, which this does
    /// not touch. A read back that shows `smartTrack` 0 does not prove the
    /// camera stopped: an off is proven only by a camera that stops moving.
    ///
    /// Callers must serialise calls per camera: the read, edit and write is
    /// not atomic, so two at once can each write a body the other changed.
    pub async fn set_ai_tracking(&self, on: bool, track_types: Option<&[&str]>) -> Result<AiCfg> {
        let mut cfg = self.get_ai_cfg().await?;
        if cfg.smart_track.is_none() {
            return Err(Error::AiTrackingUnsupported {
                why: "no smartTrack",
            });
        }
        if matches!(cfg.smart_track_mode_ability, None | Some(0)) {
            if on {
                return Err(Error::AiTrackingUnsupported {
                    why: "no smartTrackModeAbility",
                });
            }
            if cfg.smart_track == Some(0) {
                return Err(Error::AiTrackingUnsupported {
                    why: "no smartTrackModeAbility and smartTrack already 0",
                });
            }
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
        if !cfg.unknown_fields.is_empty() {
            return Err(Error::AiCfgUnknownFields {
                names: bounded_names(&cfg.unknown_fields),
            });
        }
        cfg.smart_track = Some(u8::from(on));
        self.set_ai_cfg(cfg.clone()).await?;
        let back = self.get_ai_cfg().await?;
        if let Some(field) = drift(&cfg, &back) {
            return Err(Error::AiCfgReadBackDrift { field });
        }
        Ok(back)
    }
}

/// The first field the camera owns in which `back` differs from `sent`, or
/// `None`. The read-only fields are left out. A read back that holds a name
/// [`AiCfg`] does not know differs as `unknown field`.
pub(crate) fn drift(sent: &AiCfg, back: &AiCfg) -> Option<&'static str> {
    let fields: [(&'static str, bool); 10] = [
        ("version", sent.version == back.version),
        ("channelId", sent.channel_id == back.channel_id),
        ("smartTrack", sent.smart_track == back.smart_track),
        (
            "smartTrackMode",
            sent.smart_track_mode == back.smart_track_mode,
        ),
        (
            "smartTrackType",
            sent.smart_track_type == back.smart_track_type,
        ),
        ("smartTrackPt", sent.smart_track_pt == back.smart_track_pt),
        (
            "smartTrackObjectStopDelay",
            sent.smart_track_object_stop_delay == back.smart_track_object_stop_delay,
        ),
        (
            "smartTrackObjectDisappearDelay",
            sent.smart_track_object_disappear_delay == back.smart_track_object_disappear_delay,
        ),
        (
            "cryDetectLevel",
            sent.cry_detect_level == back.cry_detect_level,
        ),
        ("unknown field", sent.unknown_fields == back.unknown_fields),
    ];
    fields.iter().find(|(_, same)| !same).map(|(name, _)| *name)
}

/// At most this many unknown names go into an error, each cut to
/// [`NAME_CHARS`] characters, so a log never carries much camera text.
const MAX_NAMES: usize = 8;
/// The longest unknown name an error keeps.
const NAME_CHARS: usize = 32;

/// The unknown names an error reports: at most [`MAX_NAMES`], each cut to
/// [`NAME_CHARS`] characters, with any character other than an ASCII letter,
/// digit, `@`, `$`, `_` or `-` replaced by `?`.
fn bounded_names(names: &[String]) -> Vec<String> {
    names
        .iter()
        .take(MAX_NAMES)
        .map(|n| {
            n.chars()
                .take(NAME_CHARS)
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '@' | '$' | '_' | '-') {
                        c
                    } else {
                        '?'
                    }
                })
                .collect()
        })
        .collect()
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
            unknown_fields: vec![],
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

    /// What the fake camera does with a write it answers 200.
    #[derive(Clone, Copy)]
    enum Keep {
        /// Stores the body.
        Body,
        /// Stores nothing: a camera that ignores the write.
        Nothing,
        /// Stores the body with `smartTrackMode` changed.
        ModeToo,
        /// Stores nothing and answers every later read with a 400.
        ThenFailReads,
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
        camera_with(start, write_code, Keep::Body).await
    }

    async fn camera_with(
        start: Option<AiCfg>,
        write_code: u16,
        keep: Keep,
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
                        match keep {
                            Keep::Body => *h.lock().unwrap() = Some(cfg.clone()),
                            Keep::Nothing => {}
                            Keep::ModeToo => {
                                let mut c = cfg.clone();
                                c.smart_track_mode = Some(9);
                                *h.lock().unwrap() = Some(c);
                            }
                            Keep::ThenFailReads => *h.lock().unwrap() = None,
                        }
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
        assert!(matches!(err, Error::AiTrackingUnsupported { .. }));
        assert!(writes.lock().unwrap().is_empty());
    }

    /// The pan and tilt camera's body from a bench read, values only.
    fn pt_read() -> AiCfg {
        AiCfg {
            smart_track_mode: Some(1),
            smart_track_mode_ability: Some(1),
            ..sample()
        }
    }

    /// The fixed camera's body from a bench read, values only.
    fn fixed_read() -> AiCfg {
        AiCfg {
            smart_track_mode_ability: Some(0),
            ..sample()
        }
    }

    #[tokio::test]
    async fn set_ai_tracking_refuses_a_camera_with_no_tracking_ability() {
        for cfg in [
            fixed_read(),
            AiCfg {
                smart_track_mode_ability: None,
                ..sample()
            },
        ] {
            let (fake, _, writes) = camera(Some(cfg), 200).await;
            for on in [true, false] {
                let err = fake.camera.set_ai_tracking(on, None).await.unwrap_err();
                assert!(
                    matches!(err, Error::AiTrackingUnsupported { .. }),
                    "{:?}",
                    err
                );
            }
            assert!(writes.lock().unwrap().is_empty(), "nothing written");
        }
    }

    #[tokio::test]
    async fn set_ai_tracking_on_the_pt_body_changes_only_smart_track() {
        let (fake, _, writes) = camera(Some(pt_read()), 200).await;
        let back = fake.camera.set_ai_tracking(true, None).await.unwrap();
        let sent = writes.lock().unwrap()[0].clone();
        assert_eq!(
            sent,
            AiCfg {
                smart_track: Some(1),
                ..pt_read()
            }
        );
        assert_eq!(back, sent);
    }

    #[tokio::test]
    async fn a_write_the_camera_ignores_is_a_drift() {
        let (fake, _, _) = camera_with(Some(pt_read()), 200, Keep::Nothing).await;
        let err = fake.camera.set_ai_tracking(true, None).await.unwrap_err();
        assert!(
            matches!(
                err,
                Error::AiCfgReadBackDrift {
                    field: "smartTrack"
                }
            ),
            "{:?}",
            err
        );
    }

    #[tokio::test]
    async fn a_read_back_with_another_field_changed_is_a_drift() {
        let (fake, _, _) = camera_with(Some(pt_read()), 200, Keep::ModeToo).await;
        let err = fake.camera.set_ai_tracking(true, None).await.unwrap_err();
        assert!(
            matches!(
                err,
                Error::AiCfgReadBackDrift {
                    field: "smartTrackMode"
                }
            ),
            "{:?}",
            err
        );
    }

    #[test]
    fn drift_leaves_out_the_read_only_fields() {
        let mut back = pt_read();
        back.smart_track_mode_ability = Some(14);
        back.detect_type = Some("people".to_string());
        back.cry_detect_ability = Some("1".to_string());
        assert_eq!(drift(&pt_read(), &back), None);
        back.smart_track_type = Some("vehicle".to_string());
        assert_eq!(drift(&pt_read(), &back), Some("smartTrackType"));
    }

    #[tokio::test]
    async fn set_ai_cfg_refuses_another_channel_or_none() {
        let (fake, _, writes) = camera(Some(sample()), 200).await;
        for channel in [Some(1), None] {
            let cfg = AiCfg {
                channel_id: channel,
                ..sample()
            };
            let err = fake.camera.set_ai_cfg(cfg).await.unwrap_err();
            assert!(
                matches!(err, Error::AiCfgChannelMismatch { .. }),
                "{:?}",
                err
            );
        }
        assert!(writes.lock().unwrap().is_empty());
        assert!(fake.received_ids().is_empty(), "nothing sent");
    }

    #[tokio::test]
    async fn set_ai_cfg_refused_by_the_camera_is_an_error() {
        let (fake, held, _) = camera(Some(sample()), 400).await;
        let err = fake.camera.set_ai_tracking(true, None).await.unwrap_err();
        assert!(
            matches!(err, Error::UnintelligibleReply { .. }),
            "{:?}",
            err
        );
        assert_eq!(held.lock().unwrap().clone(), Some(sample()));
    }

    #[tokio::test]
    async fn an_off_the_camera_ignores_is_a_drift() {
        let on = AiCfg {
            smart_track: Some(1),
            ..pt_read()
        };
        let (fake, held, writes) = camera_with(Some(on.clone()), 200, Keep::Nothing).await;
        let err = fake.camera.set_ai_tracking(false, None).await.unwrap_err();
        assert!(
            matches!(
                err,
                Error::AiCfgReadBackDrift {
                    field: "smartTrack"
                }
            ),
            "{:?}",
            err
        );
        assert_eq!(writes.lock().unwrap()[0].smart_track, Some(0));
        assert_eq!(held.lock().unwrap().clone(), Some(on));
    }

    #[tokio::test]
    async fn an_off_on_a_failed_first_read_is_unavailable_not_unsupported() {
        let (fake, _, writes) = camera(None, 200).await;
        let err = fake.camera.set_ai_tracking(false, None).await.unwrap_err();
        assert!(
            matches!(
                err,
                Error::CameraServiceUnavailable {
                    id: MSG_ID_GET_AI_CFG,
                    code: 400
                }
            ),
            "{:?}",
            err
        );
        assert!(writes.lock().unwrap().is_empty());
        assert_eq!(fake.received_ids(), vec![MSG_ID_GET_AI_CFG]);
    }

    #[tokio::test]
    async fn a_failing_read_after_the_write_is_an_error() {
        let on = AiCfg {
            smart_track: Some(1),
            ..pt_read()
        };
        let (fake, _, writes) = camera_with(Some(on), 200, Keep::ThenFailReads).await;
        let err = fake.camera.set_ai_tracking(false, None).await.unwrap_err();
        assert!(
            matches!(
                err,
                Error::CameraServiceUnavailable {
                    id: MSG_ID_GET_AI_CFG,
                    code: 400
                }
            ),
            "{:?}",
            err
        );
        assert_eq!(writes.lock().unwrap().len(), 1);
        assert_eq!(
            fake.received_ids(),
            vec![MSG_ID_GET_AI_CFG, MSG_ID_SET_AI_CFG, MSG_ID_GET_AI_CFG]
        );
    }

    #[tokio::test]
    async fn an_off_with_no_ability_writes_when_tracking_is_on() {
        for ability in [Some(0), None] {
            let start = AiCfg {
                smart_track: Some(1),
                smart_track_mode_ability: ability,
                ..fixed_read()
            };
            let (fake, _, writes) = camera(Some(start.clone()), 200).await;
            let back = fake.camera.set_ai_tracking(false, None).await.unwrap();
            assert!(!back.tracking_on());
            let sent = writes.lock().unwrap()[0].clone();
            assert_eq!(
                sent,
                AiCfg {
                    smart_track: Some(0),
                    ..start
                }
            );
        }
    }

    #[tokio::test]
    async fn set_ai_tracking_refuses_a_body_with_unknown_fields() {
        let start = AiCfg {
            smart_track: Some(1),
            unknown_fields: vec!["someFutureField".to_string()],
            ..pt_read()
        };
        let (fake, _, writes) = camera(Some(start), 200).await;
        for on in [true, false] {
            let err = fake.camera.set_ai_tracking(on, None).await.unwrap_err();
            match err {
                Error::AiCfgUnknownFields { names } => {
                    assert_eq!(names, vec!["someFutureField".to_string()])
                }
                other => panic!("{:?}", other),
            }
        }
        assert!(writes.lock().unwrap().is_empty());
    }

    #[test]
    fn drift_sees_an_unknown_field_in_the_read_back() {
        let mut back = pt_read();
        back.unknown_fields = vec!["someFutureField".to_string()];
        assert_eq!(drift(&pt_read(), &back), Some("unknown field"));
    }

    #[test]
    fn unknown_names_in_an_error_are_bounded() {
        let many: Vec<String> = (0..20).map(|i| format!("f{i}")).collect();
        assert_eq!(bounded_names(&many).len(), MAX_NAMES);
        let long = vec!["a".repeat(100), "bad name<>".to_string()];
        let b = bounded_names(&long);
        assert_eq!(b[0].len(), NAME_CHARS);
        assert_eq!(b[1], "bad?name??");
    }
}
