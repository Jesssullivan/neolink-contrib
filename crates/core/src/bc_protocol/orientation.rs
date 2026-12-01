//! Read and write the picture's flip and mirror, set in the camera's ISP.
//!
//! Message 26 reads the image settings and message 25 writes them. The reply
//! to 26 holds two elements, `<VideoInput>` and `<InputAdvanceCfg>`, and the
//! second holds `<mirror>` and `<flip>`, each 0 or 1. A write sends both
//! elements back whole, with only those two fields changed. The camera turns
//! the picture in its ISP, before it encodes it, so its streams and stills
//! should leave the camera already turned. That is not yet checked on a
//! bench camera.
//!
//! The write carries `<VideoInput>` and `<InputAdvanceCfg>` only, as the
//! client write in the message 25 capture does. A reply with a third
//! element beside them would lose it on the way back. No capture shows one.
//! The write also sends back read-only fields such as `<modeList>`, which
//! the capture's client leaves out. reolink_aio sends them back too.
//!
//! Sources for the ids and the fields:
//!
//! - `dissector/messages.md` in this repository, messages 25 and 26, with
//!   a capture of each (neolink, AGPL-3.0-or-later).
//! - reolink_aio, `reolink_aio/baichuan/baichuan.py`, `SetIsp`: it reads
//!   message 26, changes fields of `InputAdvanceCfg` and sends the whole body
//!   back as message 25 (MIT). No code is taken from it.
//!
//! `flip` turns the picture upside down and `mirror` swaps left and right.
//! Both together give a picture turned by 180 degrees, as for a camera
//! mounted upside down. A camera model may differ, so check the picture
//! after a change.

use super::{BcCamera, Error, Result};
use crate::bc::{model::*, xml::*};

/// The ability that guards the ISP settings in the camera's `AbilityInfo`,
/// `ispAdvance_rw` in the `image` module of the capture in
/// `dissector/messages.md`.
const ABILITY: &str = "ispAdvance";

/// The flip and mirror of the picture, as the camera reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Orientation {
    /// The picture is upside down.
    pub flip: bool,
    /// The picture is swapped left for right.
    pub mirror: bool,
}

impl Orientation {
    /// The turn these settings give: 0 with both off, 180 with both on, and
    /// `None` with one on, since that is a reflection and not a turn.
    pub fn rotation(&self) -> Option<u16> {
        match (self.flip, self.mirror) {
            (false, false) => Some(0),
            (true, true) => Some(180),
            _ => None,
        }
    }

    /// The settings for a turn of 0 or 180 degrees. `None` for any other.
    pub fn from_rotation(degrees: u16) -> Option<Self> {
        match degrees {
            0 => Some(Self {
                flip: false,
                mirror: false,
            }),
            180 => Some(Self {
                flip: true,
                mirror: true,
            }),
            _ => None,
        }
    }

    /// Read `flip` and `mirror` from an `<InputAdvanceCfg>` element.
    fn from_cfg(cfg: &XmlNode) -> Result<Self> {
        Ok(Self {
            flip: flag(cfg, "flip")?,
            mirror: flag(cfg, "mirror")?,
        })
    }
}

/// The 0 or 1 of field `name`. A missing field or another value is an
/// error: a camera that does not report the field may not support it.
fn flag(cfg: &XmlNode, name: &'static str) -> Result<bool> {
    match cfg.child_text(name).map(str::trim) {
        Some("0") => Ok(false),
        Some("1") => Ok(true),
        Some(_) => Err(Error::OtherString(format!(
            "the camera reported {name} as neither 0 nor 1"
        ))),
        None => Err(Error::OtherString(format!(
            "the camera's image settings have no {name} field"
        ))),
    }
}

/// Set field `name` of `cfg` to 0 or 1. It must already be there.
fn set_flag(cfg: &mut XmlNode, name: &'static str, on: bool) -> Result<()> {
    let field = cfg.child_mut(name).ok_or_else(|| {
        Error::OtherString(format!("the camera's image settings have no {name} field"))
    })?;
    field.text = Some(if on { "1" } else { "0" }.to_string());
    Ok(())
}

impl BcCamera {
    /// Message 26: the `<VideoInput>` element, when the camera sends one,
    /// and the `<InputAdvanceCfg>` element, as the camera sent them.
    async fn get_video_input(&self) -> Result<(Option<XmlNode>, XmlNode)> {
        let connection = self.get_connection();
        let msg_num = self.new_message_num();
        let mut sub = connection
            .subscribe(MSG_ID_GET_VIDEO_INPUT, msg_num)
            .await?;
        let get = Bc {
            meta: BcMeta {
                msg_id: MSG_ID_GET_VIDEO_INPUT,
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
        sub.send(get).await?;
        let msg = sub.recv().await?;
        if msg.meta.response_code != 200 {
            return Err(Error::CameraServiceUnavailable {
                id: msg.meta.msg_id,
                code: msg.meta.response_code,
            });
        }
        if let BcBody::ModernMsg(ModernMsg {
            payload:
                Some(BcPayloads::BcXml(BcXml {
                    video_input,
                    input_advance_cfg: Some(cfg),
                    ..
                })),
            ..
        }) = msg.body
        {
            Ok((video_input, cfg))
        } else {
            Err(Error::UnintelligibleReply {
                reply: std::sync::Arc::new(Box::new(msg)),
                why: "Expected InputAdvanceCfg xml but it was not received",
            })
        }
    }

    /// Read the picture's flip and mirror, with message 26.
    pub async fn get_orientation(&self) -> Result<Orientation> {
        self.has_ability_ro(ABILITY).await?;
        let (_, cfg) = self.get_video_input().await?;
        Orientation::from_cfg(&cfg)
    }

    /// Set the picture's flip, its mirror or both. `None` keeps a field as
    /// it is. Returns the settings it sent, or the settings it read when
    /// they already match, in which case nothing is written.
    ///
    /// It reads message 26, changes only `flip` and `mirror` in
    /// `<InputAdvanceCfg>` and sends both elements back whole as message 25.
    /// It refuses, and sends no write, when the camera does not report both
    /// fields. Read the settings again to prove the camera took them.
    pub async fn set_orientation(
        &self,
        flip: Option<bool>,
        mirror: Option<bool>,
    ) -> Result<Orientation> {
        if flip.is_none() && mirror.is_none() {
            return Err(Error::Other("set_orientation needs flip, mirror or both"));
        }
        self.has_ability_rw(ABILITY).await?;
        let (video_input, mut cfg) = self.get_video_input().await?;
        let now = Orientation::from_cfg(&cfg)?;
        let want = Orientation {
            flip: flip.unwrap_or(now.flip),
            mirror: mirror.unwrap_or(now.mirror),
        };
        if want == now {
            return Ok(now);
        }
        set_flag(&mut cfg, "flip", want.flip)?;
        set_flag(&mut cfg, "mirror", want.mirror)?;

        let connection = self.get_connection();
        let msg_num = self.new_message_num();
        let mut sub = connection
            .subscribe(MSG_ID_SET_VIDEO_INPUT, msg_num)
            .await?;
        let set = Bc {
            meta: BcMeta {
                msg_id: MSG_ID_SET_VIDEO_INPUT,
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
                    video_input,
                    input_advance_cfg: Some(cfg),
                    ..Default::default()
                })),
            }),
        };
        sub.send(set).await?;
        let msg = sub.recv().await?;
        if msg.meta.response_code != 200 {
            return Err(Error::CameraServiceUnavailable {
                id: msg.meta.msg_id,
                code: msg.meta.response_code,
            });
        }
        Ok(want)
    }
}

#[cfg(test)]
mod tests {
    //! An in-process fake camera, no network and no device. The settings
    //! follow the message 26 capture in `dissector/messages.md`. The values
    //! are SYNTHETIC.
    use super::*;
    use crate::bc_protocol::test_util::FakeCamera;
    use std::sync::{Arc, Mutex};

    /// The `<body>` of a message 26 reply, after the capture in
    /// `dissector/messages.md`, with `mirror` and `flip` given.
    fn reply_body(mirror: u8, flip: u8) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8" ?>
<body>
<VideoInput version="1.1">
<channelId>0</channelId>
<bright>128</bright>
<contrast>128</contrast>
<saturation>128</saturation>
<hue>128</hue>
<sharpen>128</sharpen>
</VideoInput>
<InputAdvanceCfg version="1.1">
<channelId>0</channelId>
<digitalChannel>1</digitalChannel>
<PowerLineFrequency>
<mode>50hz</mode>
<enable>0</enable>
</PowerLineFrequency>
<Exposure>
<mode>auto</mode>
<Gainctl>
<defMin>1</defMin>
<defMax>100</defMax>
<curMin>1</curMin>
<curMax>62</curMax>
</Gainctl>
<shutterLevel>1/30</shutterLevel>
<gainLevel>50</gainLevel>
</Exposure>
<DayNight>
<mode>auto</mode>
<IrcutMode>ir</IrcutMode>
<Threshold>medium</Threshold>
</DayNight>
<mirror>{mirror}</mirror>
<flip>{flip}</flip>
<nr3d>
<value>high</value>
<enable>1</enable>
</nr3d>
<unknownFutureField>7</unknownFutureField>
</InputAdvanceCfg>
</body>
"#
        )
    }

    fn parse(body: &str) -> BcXml {
        BcXml::try_parse(body.as_bytes()).expect("the reply body parses")
    }

    fn reply_meta(request: &Bc, code: u16) -> BcMeta {
        BcMeta {
            msg_id: request.meta.msg_id,
            channel_id: request.meta.channel_id,
            msg_num: request.meta.msg_num,
            response_code: code,
            stream_type: 0,
            class: 0x0000,
        }
    }

    /// A camera that holds `mirror` and `flip`, answers 26 with them and
    /// takes them from a 25 it answers with `set_code`. Every 25 payload is
    /// kept in `writes`.
    struct Isp {
        cam: FakeCamera,
        writes: Writes,
    }

    /// The `VideoInput` and `InputAdvanceCfg` of each message 25.
    type Writes = Arc<Mutex<Vec<(Option<XmlNode>, Option<XmlNode>)>>>;

    async fn isp(abilities: &[&str], mirror: u8, flip: u8, set_code: u16) -> Isp {
        let state = Arc::new(Mutex::new((mirror, flip)));
        let writes = Arc::new(Mutex::new(Vec::new()));
        let log = writes.clone();
        let cam = FakeCamera::new(abilities, move |request| match request.meta.msg_id {
            MSG_ID_GET_VIDEO_INPUT => {
                let (m, f) = *state.lock().unwrap();
                vec![Bc::new_from_xml(
                    reply_meta(request, 200),
                    parse(&reply_body(m, f)),
                )]
            }
            MSG_ID_SET_VIDEO_INPUT => {
                if let BcBody::ModernMsg(ModernMsg {
                    payload: Some(BcPayloads::BcXml(xml)),
                    ..
                }) = &request.body
                {
                    log.lock()
                        .unwrap()
                        .push((xml.video_input.clone(), xml.input_advance_cfg.clone()));
                    if set_code == 200 {
                        if let Some(cfg) = &xml.input_advance_cfg {
                            let bit = |n| (cfg.child_text(n) == Some("1")) as u8;
                            *state.lock().unwrap() = (bit("mirror"), bit("flip"));
                        }
                    }
                }
                vec![Bc::new_from_meta(reply_meta(request, set_code))]
            }
            // Any other message gets a refusal, so a wrong id fails the
            // test at once instead of waiting for a reply.
            _ => vec![Bc::new_from_meta(reply_meta(request, 400))],
        })
        .await
        .expect("fake camera");
        Isp { cam, writes }
    }

    /// The message 26 reply in `dissector/messages.md`, verbatim.
    const CAPTURE_26: &str = r#"<?xml version="1.0" encoding="UTF-8" ?>
<body>
<VideoInput version="1.1">
<channelId>0</channelId>
<bright>128</bright>
<contrast>128</contrast>
<saturation>128</saturation>
<hue>128</hue>
<sharpen>128</sharpen>
</VideoInput>
<InputAdvanceCfg version="1.1">
<channelId>0</channelId>
<digitalChannel>1</digitalChannel>
<PowerLineFrequency>
<mode>50hz</mode>
<enable>0</enable>
</PowerLineFrequency>
<Exposure>
<mode>auto</mode>
<Gainctl>
<defMin>1</defMin>
<defMax>100</defMax>
<curMin>1</curMin>
<curMax>62</curMax>
</Gainctl>
<Shutterctl>
<defMin>0</defMin>
<defMax>125</defMax>
<curMin>0</curMin>
<curMax>125</curMax>
</Shutterctl>
<shutterLevel>1/30</shutterLevel>
<gainLevel>50</gainLevel>
</Exposure>
<Scene>
<mode>auto</mode>
<modeList>auto, manual</modeList>
<Redgain>
<min>0</min>
<max>255</max>
<cur>128</cur>
</Redgain>
<Bluegain>
<min>0</min>
<max>255</max>
<cur>128</cur>
</Bluegain>
</Scene>
<DayNight>
<mode>auto</mode>
<IrcutMode>ir</IrcutMode>
<Threshold>medium</Threshold>
</DayNight>
<BLC>
<enable>0</enable>
<mode>backLight</mode>
<backlight>
<min>0</min>
<max>255</max>
<cur>128</cur>
</backlight>
<dynamicrange>
<min>0</min>
<max>255</max>
<cur>128</cur>
</dynamicrange>
</BLC>
<mirror>0</mirror>
<flip>0</flip>
<Iris>
<enable>0</enable>
<state>success</state>
<focusAutoiris>0</focusAutoiris>
</Iris>
<nr3d>
<value>high</value>
<enable>1</enable>
</nr3d>
</InputAdvanceCfg>
</body>
"#;

    /// The capture parses, and writes back byte for byte, past the XML
    /// declaration and with the line breaks between elements dropped.
    #[test]
    fn the_capture_writes_back_byte_for_byte() {
        let xml = parse(CAPTURE_26);
        let cfg = xml.input_advance_cfg.as_ref().expect("InputAdvanceCfg");
        assert_eq!(
            Orientation::from_cfg(cfg).unwrap(),
            Orientation {
                flip: false,
                mirror: false
            }
        );
        let wire = xml.serialize(vec![]).expect("serializes");
        let written = String::from_utf8(wire).expect("utf-8");
        let body = |s: &str| {
            let at = s.find("<body>").expect("a body");
            s[at..].replace('\n', "")
        };
        assert_eq!(body(&written), body(CAPTURE_26));
    }

    /// Edge cases the captures do not hold: an empty element, an attribute
    /// with text, a repeated name and text that needs escaping.
    #[test]
    fn xml_node_keeps_the_edge_cases() {
        let body = r#"<?xml version="1.0" encoding="UTF-8" ?>
<body>
<InputAdvanceCfg version="1.1">
<empty/>
<withAttr unit="ms">40</withAttr>
<item>1</item>
<other>x</other>
<item>2</item>
<escaped>a &amp; b &lt;c&gt;</escaped>
</InputAdvanceCfg>
</body>
"#;
        let xml = parse(body);
        let cfg = xml.input_advance_cfg.as_ref().unwrap();
        let names: Vec<&str> = cfg.children.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["empty", "withAttr", "item", "other", "item", "escaped"]
        );
        assert_eq!(cfg.child("empty"), Some(&XmlNode::default()));
        let with_attr = cfg.child("withAttr").unwrap();
        assert_eq!(
            with_attr.attributes,
            vec![("unit".to_string(), "ms".to_string())]
        );
        assert_eq!(with_attr.text.as_deref(), Some("40"));
        assert_eq!(cfg.child_text("escaped"), Some("a & b <c>"));
        let written = String::from_utf8(xml.serialize(vec![]).unwrap()).unwrap();
        assert!(
            written.ends_with(
                r#"<body><InputAdvanceCfg version="1.1"><empty/><withAttr unit="ms">40</withAttr><item>1</item><other>x</other><item>2</item><escaped>a &amp; b &lt;c&gt;</escaped></InputAdvanceCfg></body>"#
            ),
            "{}",
            written
        );
        assert_eq!(parse(&written), xml);
    }

    #[test]
    fn rotation_maps_both_ways() {
        let both = Orientation::from_rotation(180).unwrap();
        assert!(both.flip && both.mirror);
        assert_eq!(both.rotation(), Some(180));
        let none = Orientation::from_rotation(0).unwrap();
        assert!(!none.flip && !none.mirror);
        assert_eq!(none.rotation(), Some(0));
        assert_eq!(Orientation::from_rotation(90), None);
        let one = Orientation {
            flip: true,
            mirror: false,
        };
        assert_eq!(one.rotation(), None);
    }

    #[test]
    fn reply_keeps_every_field_in_order() {
        let xml = parse(&reply_body(0, 1));
        let cfg = xml.input_advance_cfg.expect("InputAdvanceCfg");
        assert_eq!(
            cfg.attributes,
            vec![("version".to_string(), "1.1".to_string())]
        );
        let names: Vec<&str> = cfg.children.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "channelId",
                "digitalChannel",
                "PowerLineFrequency",
                "Exposure",
                "DayNight",
                "mirror",
                "flip",
                "nr3d",
                "unknownFutureField"
            ]
        );
        assert_eq!(
            cfg.child("Exposure")
                .and_then(|e| e.child("Gainctl"))
                .and_then(|g| g.child_text("curMax")),
            Some("62")
        );
        assert_eq!(cfg.child_text("shutterLevel"), None);
        assert_eq!(
            cfg.child("Exposure").unwrap().child_text("shutterLevel"),
            Some("1/30")
        );
        let video = xml.video_input.expect("VideoInput");
        assert_eq!(video.child_text("sharpen"), Some("128"));
    }

    /// A parse, a write and a parse again give the same elements, so a
    /// message 25 carries back every field the camera sent.
    #[test]
    fn reply_survives_a_round_trip() {
        let xml = parse(&reply_body(1, 0));
        let bytes = xml.serialize(vec![]).expect("serializes");
        let text = String::from_utf8(bytes).expect("utf-8");
        assert!(
            text.contains(r#"<InputAdvanceCfg version="1.1">"#),
            "{}",
            text
        );
        assert!(
            text.contains("<mirror>1</mirror><flip>0</flip>"),
            "{}",
            text
        );
        assert!(
            text.contains("<shutterLevel>1/30</shutterLevel>"),
            "{}",
            text
        );
        let again = parse(&text);
        assert_eq!(again.video_input, xml.video_input);
        assert_eq!(again.input_advance_cfg, xml.input_advance_cfg);
        let video_at = text.find("<VideoInput").unwrap();
        let cfg_at = text.find("<InputAdvanceCfg").unwrap();
        assert!(video_at < cfg_at, "VideoInput must come first: {}", text);
    }

    /// The same through the wire codec, header and all.
    #[test]
    fn write_message_survives_the_codec() {
        use crate::bc::crypto::EncryptionProtocol;
        let xml = parse(&reply_body(1, 1));
        let msg = Bc {
            meta: BcMeta {
                msg_id: MSG_ID_SET_VIDEO_INPUT,
                channel_id: 0,
                msg_num: 3,
                response_code: 0,
                stream_type: 0,
                class: 0x6414,
            },
            body: BcBody::ModernMsg(ModernMsg {
                extension: Some(Extension {
                    channel_id: Some(0),
                    ..Default::default()
                }),
                payload: Some(BcPayloads::BcXml(BcXml {
                    video_input: xml.video_input.clone(),
                    input_advance_cfg: xml.input_advance_cfg.clone(),
                    ..Default::default()
                })),
            }),
        };
        let wire = msg
            .serialize(vec![], &EncryptionProtocol::BCEncrypt)
            .expect("serializes");
        let context = BcContext::new_with_encryption(EncryptionProtocol::BCEncrypt);
        let back = Bc::deserialize(&context, &mut bytes::BytesMut::from(wire.as_slice()))
            .expect("deserializes");
        assert_eq!(back.meta.msg_id, MSG_ID_SET_VIDEO_INPUT);
        match back.body {
            BcBody::ModernMsg(ModernMsg {
                payload: Some(BcPayloads::BcXml(back_xml)),
                ..
            }) => {
                assert_eq!(back_xml.video_input, xml.video_input);
                assert_eq!(back_xml.input_advance_cfg, xml.input_advance_cfg);
            }
            other => panic!("expected an XML payload, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn get_reads_flip_and_mirror() {
        let cam = isp(&[ABILITY], 1, 0, 200).await;
        let got = cam.cam.camera.get_orientation().await.expect("reads");
        assert_eq!(
            got,
            Orientation {
                flip: false,
                mirror: true
            }
        );
        assert_eq!(cam.cam.received_ids(), vec![MSG_ID_GET_VIDEO_INPUT]);
    }

    /// Setting 180 sends 25 with mirror and flip on and every other field
    /// as the camera sent it, and a read afterwards shows 180.
    #[tokio::test]
    async fn set_rotation_writes_only_the_two_fields() {
        let cam = isp(&[ABILITY], 0, 0, 200).await;
        let want = Orientation::from_rotation(180).unwrap();
        let sent = cam
            .cam
            .camera
            .set_orientation(Some(want.flip), Some(want.mirror))
            .await
            .expect("sets");
        assert_eq!(sent, want);
        assert_eq!(
            cam.cam.received_ids(),
            vec![MSG_ID_GET_VIDEO_INPUT, MSG_ID_SET_VIDEO_INPUT]
        );

        let writes = cam.writes.lock().unwrap().clone();
        assert_eq!(writes.len(), 1);
        let (video, cfg) = writes[0].clone();
        let before = parse(&reply_body(0, 0));
        let after = parse(&reply_body(1, 1));
        assert_eq!(video, before.video_input);
        assert_eq!(cfg, after.input_advance_cfg);

        let read = cam.cam.camera.get_orientation().await.expect("reads");
        assert_eq!(read.rotation(), Some(180));
    }

    #[tokio::test]
    async fn set_one_field_keeps_the_other() {
        let cam = isp(&[ABILITY], 1, 0, 200).await;
        let sent = cam
            .cam
            .camera
            .set_orientation(Some(true), None)
            .await
            .expect("sets");
        assert_eq!(
            sent,
            Orientation {
                flip: true,
                mirror: true
            }
        );
        let writes = cam.writes.lock().unwrap().clone();
        let cfg = writes[0].1.clone().unwrap();
        assert_eq!(cfg.child_text("mirror"), Some("1"));
        assert_eq!(cfg.child_text("flip"), Some("1"));
    }

    #[tokio::test]
    async fn set_to_the_same_value_writes_nothing() {
        let cam = isp(&[ABILITY], 1, 1, 200).await;
        let sent = cam
            .cam
            .camera
            .set_orientation(Some(true), Some(true))
            .await
            .expect("no change is fine");
        assert_eq!(sent.rotation(), Some(180));
        assert_eq!(cam.cam.received_ids(), vec![MSG_ID_GET_VIDEO_INPUT]);
        assert!(cam.writes.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_refused_write_is_an_error() {
        let cam = isp(&[ABILITY], 0, 0, 400).await;
        match cam.cam.camera.set_orientation(Some(true), Some(true)).await {
            Err(Error::CameraServiceUnavailable { id, code: 400 }) => {
                assert_eq!(id, MSG_ID_SET_VIDEO_INPUT)
            }
            other => panic!("expected a 400 refusal, got {:?}", other),
        }
        let read = cam.cam.camera.get_orientation().await.expect("reads");
        assert_eq!(read.rotation(), Some(0));
    }

    #[tokio::test]
    async fn no_ability_sends_nothing() {
        let cam = isp(&["ledState"], 0, 0, 200).await;
        assert!(matches!(
            cam.cam.camera.get_orientation().await,
            Err(Error::MissingAbility { .. })
        ));
        assert!(matches!(
            cam.cam.camera.set_orientation(Some(true), Some(true)).await,
            Err(Error::MissingAbility { .. })
        ));
        assert!(cam.cam.received_ids().is_empty());
    }

    #[tokio::test]
    async fn set_with_nothing_to_set_sends_nothing() {
        let cam = isp(&[ABILITY], 0, 0, 200).await;
        assert!(cam.cam.camera.set_orientation(None, None).await.is_err());
        assert!(cam.cam.received_ids().is_empty());
    }

    /// A camera whose settings carry no flip field gets no write.
    #[tokio::test]
    async fn no_flip_field_means_no_write() {
        let cam = FakeCamera::new(&[ABILITY], |request| match request.meta.msg_id {
            MSG_ID_GET_VIDEO_INPUT => {
                let body = reply_body(0, 0).replace("<flip>0</flip>\n", "");
                vec![Bc::new_from_xml(reply_meta(request, 200), parse(&body))]
            }
            _ => vec![Bc::new_from_meta(reply_meta(request, 200))],
        })
        .await
        .expect("fake camera");
        assert!(cam.camera.get_orientation().await.is_err());
        assert!(cam
            .camera
            .set_orientation(Some(true), Some(true))
            .await
            .is_err());
        assert_eq!(
            cam.received_ids(),
            vec![MSG_ID_GET_VIDEO_INPUT, MSG_ID_GET_VIDEO_INPUT]
        );
    }
}
