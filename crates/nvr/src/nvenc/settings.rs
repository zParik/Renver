//! What the encoder is told to do. The values are those that FFmpeg sets for
//! its preset p4 with high quality and a variable bit rate, so the video is
//! the same whichever of the two encodes it.

use super::api::sys;

/// Seconds between key frames. A clip can be up to this much longer than asked.
const KEY_FRAME_SECS: u32 = 2;
/// The rounding of red, green and blue to brightness and colors that NVENC
/// does by itself, by its number in the standards. The other two say that
/// nothing more is known.
const BT470BG: sys::NV_ENC_VUI_MATRIX_COEFFS = sys::NV_ENC_VUI_MATRIX_COEFFS_BT470BG;
const ANY_PRIMARIES: sys::NV_ENC_VUI_COLOR_PRIMARIES = sys::NV_ENC_VUI_COLOR_PRIMARIES_UNSPECIFIED;
const ANY_TRANSFER: sys::NV_ENC_VUI_TRANSFER_CHARACTERISTIC = sys::NV_ENC_VUI_TRANSFER_CHARACTERISTIC_UNSPECIFIED;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    /// The codec that the config calls `name`.
    pub fn of(name: &str) -> Option<Self> {
        match name {
            "h264" => Some(Self::H264),
            "hevc" => Some(Self::Hevc),
            "av1" => Some(Self::Av1),
            _ => None,
        }
    }

    pub fn guid(self) -> sys::GUID {
        match self {
            Self::H264 => sys::NV_ENC_CODEC_H264_GUID,
            Self::Hevc => sys::NV_ENC_CODEC_HEVC_GUID,
            Self::Av1 => sys::NV_ENC_CODEC_AV1_GUID,
        }
    }
}

/// What the recording needs of the encoder.
pub struct Wish {
    pub codec: Codec,
    pub size: (u32, u32),
    pub fps: u32,
    /// Bits a second.
    pub bit_rate: i64,
}

impl Wish {
    /// Frames from one key frame to the next.
    pub fn key_frames(&self) -> u32 {
        self.fps * KEY_FRAME_SECS
    }
}

/// Changes the settings of a preset to those of `wish`.
pub fn apply(config: &mut sys::NV_ENC_CONFIG, wish: &Wish) {
    config.version = sys::NV_ENC_CONFIG_VER;
    config.gopLength = wish.key_frames();
    // No frame needs one that comes after it.
    config.frameIntervalP = 1;
    config.frameFieldMode = sys::NV_ENC_PARAMS_FRAME_FIELD_MODE_FRAME;

    let rc = &mut config.rcParams;
    rc.rateControlMode = sys::NV_ENC_PARAMS_RC_VBR;
    rc.averageBitRate = wish.bit_rate.min(u32::MAX.into()) as u32;
    rc.maxBitRate = (wish.bit_rate * 3 / 2).min(u32::MAX.into()) as u32;
    rc.vbvBufferSize = (wish.bit_rate * 2).min(i32::MAX.into()) as u32;
    rc.multiPass = sys::NV_ENC_MULTI_PASS_DISABLED;
    rc.set_enableInitialRCQP(1);
    rc.initialRCQP = sys::NV_ENC_QP { qpInterP: 26, qpInterB: 34, qpIntra: 21 };

    match wish.codec {
        Codec::H264 => {
            config.profileGUID = sys::NV_ENC_H264_PROFILE_HIGH_GUID;
            // SAFETY: the preset is for this codec, so this member is the one
            // in use. It holds plain numbers.
            let h264 = unsafe { &mut config.encodeCodecConfig.h264Config };
            h264.idrPeriod = wish.key_frames();
            h264.level = sys::NV_ENC_LEVEL_AUTOSELECT;
            h264.chromaFormatIDC = 1;
            // One slice for each frame.
            (h264.sliceMode, h264.sliceModeData) = (3, 1);
            // MP4 needs the stream headers up front, not inside the packets.
            h264.set_disableSPSPPS(1);
            h264.set_repeatSPSPPS(0);
            h264.set_outputPictureTimingSEI(1);
            (h264.maxNumRefFrames, h264.numRefL0, h264.numRefL1) = (0, 0, 0);
            let vui = &mut h264.h264VUIParameters;
            (vui.videoSignalTypePresentFlag, vui.colourDescriptionPresentFlag, vui.videoFullRangeFlag) = (1, 1, 0);
            (vui.colourMatrix, vui.colourPrimaries, vui.transferCharacteristics) = (BT470BG, ANY_PRIMARIES, ANY_TRANSFER);
            vui.bitstreamRestrictionFlag = 1;
        }
        Codec::Hevc => {
            config.profileGUID = sys::NV_ENC_HEVC_PROFILE_MAIN_GUID;
            // SAFETY: as above.
            let hevc = unsafe { &mut config.encodeCodecConfig.hevcConfig };
            hevc.idrPeriod = wish.key_frames();
            (hevc.level, hevc.tier) = (sys::NV_ENC_LEVEL_AUTOSELECT, sys::NV_ENC_TIER_HEVC_MAIN);
            hevc.set_chromaFormatIDC(1);
            hevc.set_pixelBitDepthMinus8(0);
            (hevc.sliceMode, hevc.sliceModeData) = (3, 1);
            hevc.set_disableSPSPPS(1);
            hevc.set_repeatSPSPPS(0);
            hevc.set_outputPictureTimingSEI(1);
            (hevc.maxNumRefFramesInDPB, hevc.numRefL0, hevc.numRefL1) = (0, 0, 0);
            let vui = &mut hevc.hevcVUIParameters;
            (vui.videoSignalTypePresentFlag, vui.colourDescriptionPresentFlag, vui.videoFullRangeFlag) = (1, 1, 0);
            (vui.colourMatrix, vui.colourPrimaries, vui.transferCharacteristics) = (BT470BG, ANY_PRIMARIES, ANY_TRANSFER);
        }
        Codec::Av1 => {
            config.profileGUID = sys::NV_ENC_AV1_PROFILE_MAIN_GUID;
            // SAFETY: as above.
            let av1 = unsafe { &mut config.encodeCodecConfig.av1Config };
            av1.idrPeriod = wish.key_frames();
            (av1.level, av1.tier) = (sys::NV_ENC_LEVEL_AV1_AUTOSELECT, sys::NV_ENC_TIER_AV1_0);
            av1.set_chromaFormatIDC(1);
            av1.set_inputPixelBitDepthMinus8(0);
            av1.set_pixelBitDepthMinus8(0);
            av1.set_outputAnnexBFormat(0);
            // MP4 needs the header in every key frame.
            av1.set_disableSeqHdr(0);
            av1.set_repeatSeqHdr(1);
            (av1.maxNumRefFramesInDPB, av1.numFwdRefs, av1.numBwdRefs) = (0, 0, 0);
            (av1.matrixCoefficients, av1.colorPrimaries, av1.transferCharacteristics) = (BT470BG, ANY_PRIMARIES, ANY_TRANSFER);
            av1.colorRange = 0;
        }
    }
}

/// What a session of `wish` starts with. It points to `config`.
pub fn start(config: &mut sys::NV_ENC_CONFIG, wish: &Wish) -> sys::NV_ENC_INITIALIZE_PARAMS {
    let (width, height) = wish.size;
    sys::NV_ENC_INITIALIZE_PARAMS {
        version: sys::NV_ENC_INITIALIZE_PARAMS_VER,
        encodeGUID: wish.codec.guid(),
        presetGUID: sys::NV_ENC_PRESET_P4_GUID,
        tuningInfo: sys::NV_ENC_TUNING_INFO_HIGH_QUALITY,
        encodeWidth: width,
        encodeHeight: height,
        darWidth: width,
        darHeight: height,
        frameRateNum: wish.fps,
        frameRateDen: 1,
        // The library chooses which frames are key frames.
        enablePTD: 1,
        encodeConfig: config,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wish(codec: Codec) -> Wish {
        Wish { codec, size: (2560, 1440), fps: 60, bit_rate: 30_000_000 }
    }

    fn applied(wish: &Wish) -> sys::NV_ENC_CONFIG {
        let mut config = sys::NV_ENC_CONFIG::default();
        apply(&mut config, wish);
        config
    }

    #[test]
    fn every_codec_gets_the_bit_rate_and_the_key_frames() {
        for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
            let config = applied(&wish(codec));
            assert_eq!((config.gopLength, config.frameIntervalP), (120, 1));
            let rc = &config.rcParams;
            assert_eq!((rc.rateControlMode, rc.averageBitRate, rc.maxBitRate, rc.vbvBufferSize), (sys::NV_ENC_PARAMS_RC_VBR, 30_000_000, 45_000_000, 60_000_000));
            assert_eq!((rc.enableInitialRCQP(), rc.initialRCQP.qpInterP, rc.initialRCQP.qpIntra, rc.initialRCQP.qpInterB), (1, 26, 21, 34));
            assert_eq!(rc.multiPass, sys::NV_ENC_MULTI_PASS_DISABLED);
        }
    }

    #[test]
    fn a_buffer_that_does_not_fit_is_cut() {
        let config = applied(&Wish { bit_rate: 2_000_000_000, ..wish(Codec::H264) });
        assert_eq!((config.rcParams.averageBitRate, config.rcParams.maxBitRate, config.rcParams.vbvBufferSize), (2_000_000_000, 3_000_000_000, i32::MAX as u32));
    }

    #[test]
    fn h264_has_its_headers_outside_the_packets() {
        let config = applied(&wish(Codec::H264));
        assert_eq!(config.profileGUID, sys::NV_ENC_H264_PROFILE_HIGH_GUID);
        // SAFETY: `apply` filled in this member.
        let h264 = unsafe { &config.encodeCodecConfig.h264Config };
        assert_eq!((h264.disableSPSPPS(), h264.repeatSPSPPS(), h264.idrPeriod, h264.sliceMode, h264.sliceModeData, h264.outputPictureTimingSEI(), h264.chromaFormatIDC), (1, 0, 120, 3, 1, 1, 1));
        let vui = &h264.h264VUIParameters;
        assert_eq!((vui.videoSignalTypePresentFlag, vui.videoFullRangeFlag, vui.colourDescriptionPresentFlag, vui.colourMatrix, vui.colourPrimaries, vui.transferCharacteristics), (1, 0, 1, 5, 2, 2));
        assert_eq!(vui.bitstreamRestrictionFlag, 1);
    }

    #[test]
    fn hevc_has_its_headers_outside_the_packets() {
        let config = applied(&wish(Codec::Hevc));
        assert_eq!(config.profileGUID, sys::NV_ENC_HEVC_PROFILE_MAIN_GUID);
        // SAFETY: `apply` filled in this member.
        let hevc = unsafe { &config.encodeCodecConfig.hevcConfig };
        assert_eq!((hevc.disableSPSPPS(), hevc.repeatSPSPPS(), hevc.idrPeriod, hevc.sliceMode, hevc.sliceModeData, hevc.outputPictureTimingSEI(), hevc.chromaFormatIDC()), (1, 0, 120, 3, 1, 1, 1));
        let vui = &hevc.hevcVUIParameters;
        assert_eq!((vui.videoSignalTypePresentFlag, vui.videoFullRangeFlag, vui.colourDescriptionPresentFlag, vui.colourMatrix, vui.colourPrimaries, vui.transferCharacteristics), (1, 0, 1, 5, 2, 2));
    }

    /// MP4 needs the header of AV1 in every key frame.
    #[test]
    fn av1_repeats_its_header() {
        let config = applied(&wish(Codec::Av1));
        assert_eq!(config.profileGUID, sys::NV_ENC_AV1_PROFILE_MAIN_GUID);
        // SAFETY: `apply` filled in this member.
        let av1 = unsafe { &config.encodeCodecConfig.av1Config };
        assert_eq!((av1.disableSeqHdr(), av1.repeatSeqHdr(), av1.outputAnnexBFormat(), av1.idrPeriod, av1.chromaFormatIDC()), (0, 1, 0, 120, 1));
        assert_eq!((av1.matrixCoefficients, av1.colorPrimaries, av1.transferCharacteristics, av1.colorRange), (5, 2, 2, 0));
        assert_eq!(av1.level, sys::NV_ENC_LEVEL_AV1_AUTOSELECT);
    }

    #[test]
    fn what_is_not_named_stays_as_the_preset_has_it() {
        let mut config = sys::NV_ENC_CONFIG::default();
        config.rcParams.set_enableAQ(1);
        config.monoChromeEncoding = 1;
        apply(&mut config, &wish(Codec::H264));
        assert_eq!((config.rcParams.enableAQ(), config.monoChromeEncoding), (1, 1));
    }

    #[test]
    fn the_session_gets_the_size_and_the_preset() {
        let mut config = sys::NV_ENC_CONFIG::default();
        let at: *mut _ = &mut config;
        let start = start(&mut config, &wish(Codec::Hevc));
        assert_eq!((start.encodeWidth, start.encodeHeight, start.darWidth, start.darHeight, start.frameRateNum, start.frameRateDen), (2560, 1440, 2560, 1440, 60, 1));
        assert_eq!((start.enablePTD, start.enableEncodeAsync, start.tuningInfo, start.version), (1, 0, sys::NV_ENC_TUNING_INFO_HIGH_QUALITY, sys::NV_ENC_INITIALIZE_PARAMS_VER));
        assert_eq!((start.encodeGUID, start.presetGUID, start.encodeConfig), (sys::NV_ENC_CODEC_HEVC_GUID, sys::NV_ENC_PRESET_P4_GUID, at));
    }

    #[test]
    fn codecs_have_the_names_of_the_config() {
        assert_eq!(["h264", "hevc", "av1"].map(Codec::of), [Some(Codec::H264), Some(Codec::Hevc), Some(Codec::Av1)]);
        assert_eq!(Codec::of("vp9"), None);
    }
}
