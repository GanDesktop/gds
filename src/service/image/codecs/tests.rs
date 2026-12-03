use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::{sniff_modern_format, unpremultiply_rgba8};
use crate::service::image::{
    Error,
    decode::{DecodeLimits, decode_origin},
    metadata::inspect_bytes,
    source::{Format, MemoryOrigin, Origin},
};

/// Minimal 1x1 8-bit 4:2:0 AV1 keyframe OBU (Temporal Delimiter + Sequence Header + Keyframe).
const SAMPLE_AV1_OBU: &[u8] = &[
    0x12, 0x00, 0x0A, 0x09, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7D, 0xFC, 0xC0, 0x20, 0x32, 0x17, 0x10,
    0x01, 0x91, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x68, 0xD2, 0x16, 0x8C, 0x64,
    0xBE, 0x2E, 0xC7, 0xDA, 0xEE, 0x96,
];

/// Minimal valid naked JPEG XL codestream.
const SAMPLE_JXL_CODESTREAM: &[u8] = &[
    0xFF, 0x0A, 0x30, 0x54, 0x10, 0x09, 0x08, 0x06, 0x01, 0x00, 0x78, 0x00, 0x4B, 0x38, 0x41, 0x3C,
    0xB6, 0x3A, 0x51, 0xFE, 0x00, 0x47, 0x1E, 0xA0, 0x85, 0xB8, 0x27, 0x1A, 0x48, 0x45, 0x84, 0x1B,
    0x71, 0x4F, 0xA8, 0x3E, 0x8E, 0x30, 0x03, 0x92, 0x84, 0x01,
];

fn make_box(box_type: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(box_type);
    out.extend_from_slice(payload);
    out
}

fn make_full_box(box_type: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(4 + body.len());
    payload.push(version);
    payload.push(((flags >> 16) & 0xFF) as u8);
    payload.push(((flags >> 8) & 0xFF) as u8);
    payload.push((flags & 0xFF) as u8);
    payload.extend_from_slice(body);
    make_box(box_type, &payload)
}

fn build_sample_avif() -> Vec<u8> {
    let mut ftyp_body = Vec::new();
    ftyp_body.extend_from_slice(b"avif");
    ftyp_body.extend_from_slice(&0u32.to_be_bytes());
    ftyp_body.extend_from_slice(b"avifmif1miaf");
    let ftyp = make_box(b"ftyp", &ftyp_body);

    let mut hdlr_body = Vec::new();
    hdlr_body.extend_from_slice(&0u32.to_be_bytes());
    hdlr_body.extend_from_slice(b"pict");
    hdlr_body.extend_from_slice(&[0u8; 13]);
    let hdlr = make_full_box(b"hdlr", 0, 0, &hdlr_body);

    let pitm = make_full_box(b"pitm", 0, 0, &1u16.to_be_bytes());

    let mut infe_body = Vec::new();
    infe_body.extend_from_slice(&1u16.to_be_bytes());
    infe_body.extend_from_slice(&0u16.to_be_bytes());
    infe_body.extend_from_slice(b"av01");
    infe_body.push(0);
    let infe = make_full_box(b"infe", 2, 0, &infe_body);

    let mut iinf_body = Vec::new();
    iinf_body.extend_from_slice(&1u16.to_be_bytes());
    iinf_body.extend_from_slice(&infe);
    let iinf = make_full_box(b"iinf", 0, 0, &iinf_body);

    let mut ispe_body = Vec::new();
    ispe_body.extend_from_slice(&1u32.to_be_bytes());
    ispe_body.extend_from_slice(&1u32.to_be_bytes());
    let ispe = make_full_box(b"ispe", 0, 0, &ispe_body);

    let pixi = make_full_box(b"pixi", 0, 0, &[3, 8, 8, 8]);
    let av1c = make_box(b"av1C", &[0x81, 0x00, 0x0C, 0x00]);
    let colr = make_box(b"colr", &[b'n', b'c', b'l', b'x', 0, 1, 0, 13, 0, 6, 0x80]);

    let mut ipco_body = Vec::new();
    ipco_body.extend_from_slice(&ispe);
    ipco_body.extend_from_slice(&pixi);
    ipco_body.extend_from_slice(&av1c);
    ipco_body.extend_from_slice(&colr);
    let ipco = make_box(b"ipco", &ipco_body);

    let mut ipma_body = Vec::new();
    ipma_body.extend_from_slice(&1u32.to_be_bytes());
    ipma_body.extend_from_slice(&1u16.to_be_bytes());
    ipma_body.push(4);
    ipma_body.push(1);
    ipma_body.push(2);
    ipma_body.push(0x80 | 3);
    ipma_body.push(4);
    let ipma = make_full_box(b"ipma", 0, 0, &ipma_body);

    let mut iprp_body = Vec::new();
    iprp_body.extend_from_slice(&ipco);
    iprp_body.extend_from_slice(&ipma);
    let iprp = make_box(b"iprp", &iprp_body);

    let idat = make_box(b"idat", SAMPLE_AV1_OBU);

    let mut iloc_body = Vec::new();
    iloc_body.push(0x44); // offset_size=4, length_size=4
    iloc_body.push(0x00); // base_offset_size=0, index_size=0
    iloc_body.extend_from_slice(&1u16.to_be_bytes()); // item_count = 1
    iloc_body.extend_from_slice(&1u16.to_be_bytes()); // item_id = 1
    iloc_body.extend_from_slice(&1u16.to_be_bytes()); // construction_method = 1 (idat)
    iloc_body.extend_from_slice(&0u16.to_be_bytes()); // data_reference_index = 0
    iloc_body.extend_from_slice(&1u16.to_be_bytes()); // extent_count = 1
    iloc_body.extend_from_slice(&0u32.to_be_bytes()); // extent_offset = 0
    iloc_body.extend_from_slice(&(SAMPLE_AV1_OBU.len() as u32).to_be_bytes());
    let iloc = make_full_box(b"iloc", 1, 0, &iloc_body);

    let mut meta_children = Vec::new();
    meta_children.extend_from_slice(&hdlr);
    meta_children.extend_from_slice(&pitm);
    meta_children.extend_from_slice(&iinf);
    meta_children.extend_from_slice(&iprp);
    meta_children.extend_from_slice(&iloc);
    meta_children.extend_from_slice(&idat);
    let meta = make_full_box(b"meta", 0, 0, &meta_children);

    let mut out = Vec::with_capacity(ftyp.len() + meta.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&meta);
    out
}

fn push_bits(bits: &mut Vec<u8>, value: u32, count: u32) {
    for i in (0..count).rev() {
        let bit = if i < 32 { (value >> i) & 1 } else { 0 };
        bits.push(bit as u8);
    }
}

fn push_ue(bits: &mut Vec<u8>, value: u32) {
    let code = value + 1;
    let nbits = 32 - code.leading_zeros();
    for _ in 0..nbits - 1 {
        bits.push(0);
    }
    push_bits(bits, code, nbits);
}

fn pack_rbsp_to_ebsp(bits: &[u8]) -> Vec<u8> {
    let mut padded = bits.to_vec();
    padded.push(1); // rbsp_stop_one_bit
    while !padded.len().is_multiple_of(8) {
        padded.push(0);
    }
    let mut rbsp = Vec::with_capacity(padded.len() / 8);
    for chunk in padded.as_chunks::<8>().0 {
        let mut byte = 0u8;
        for (i, &b) in chunk.iter().enumerate() {
            byte |= b << (7 - i);
        }
        rbsp.push(byte);
    }
    let mut ebsp = Vec::with_capacity(rbsp.len() + 4);
    let mut zeros = 0u32;
    for byte in rbsp {
        if zeros >= 2 && byte <= 3 {
            ebsp.push(0x03);
            zeros = 0;
        }
        ebsp.push(byte);
        if byte == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
    ebsp
}

/// Builds a minimal spec-valid 16x16 monochrome 8-bit HEIC still image (SPS + PPS + IDR I-slice).
fn build_sample_heic() -> Vec<u8> {
    // 1. Minimal 16x16 monochrome 8-bit SPS (CTB=16, minCB=16, minTB=16, maxTB=16).
    let mut sps_bits = Vec::new();
    push_bits(&mut sps_bits, 0, 4); // sps_video_parameter_set_id
    push_bits(&mut sps_bits, 0, 3); // sps_max_sub_layers_minus1
    push_bits(&mut sps_bits, 0, 1); // sps_temporal_id_nesting_flag
    push_bits(&mut sps_bits, 0, 96); // profile_tier_level (general)
    push_ue(&mut sps_bits, 0); // sps_seq_parameter_set_id
    push_ue(&mut sps_bits, 0); // chroma_format_idc = 0 (monochrome)
    push_ue(&mut sps_bits, 16); // pic_width_in_luma_samples
    push_ue(&mut sps_bits, 16); // pic_height_in_luma_samples
    push_bits(&mut sps_bits, 0, 1); // conformance_window_flag = 0
    push_ue(&mut sps_bits, 0); // bit_depth_luma_minus8 = 0
    push_ue(&mut sps_bits, 0); // bit_depth_chroma_minus8 = 0
    push_ue(&mut sps_bits, 0); // log2_max_pic_order_cnt_lsb_minus4 = 0
    push_bits(&mut sps_bits, 0, 1); // sps_sub_layer_ordering_info_present_flag = 0
    push_ue(&mut sps_bits, 0); // sps_max_dec_pic_buffering_minus1
    push_ue(&mut sps_bits, 0); // sps_max_num_reorder_pics
    push_ue(&mut sps_bits, 0); // sps_max_latency_increase_plus1
    push_ue(&mut sps_bits, 1); // log2_min_luma_coding_block_size_minus3 = 1 -> 16
    push_ue(&mut sps_bits, 0); // log2_diff_max_min_luma_coding_block_size = 0 -> CTB=16
    push_ue(&mut sps_bits, 1); // log2_min_luma_transform_block_size_minus2 = 1 -> 8 (< minCB)
    push_ue(&mut sps_bits, 1); // log2_diff_max_min_luma_transform_block_size = 1 -> maxTB=16
    push_ue(&mut sps_bits, 0); // max_transform_hierarchy_depth_inter = 0
    push_ue(&mut sps_bits, 0); // max_transform_hierarchy_depth_intra = 0
    push_bits(&mut sps_bits, 0, 1); // scaling_list_enabled_flag = 0
    push_bits(&mut sps_bits, 0, 1); // amp_enabled_flag = 0
    push_bits(&mut sps_bits, 0, 1); // sample_adaptive_offset_enabled_flag = 0
    push_bits(&mut sps_bits, 0, 1); // pcm_enabled_flag = 0
    push_ue(&mut sps_bits, 0); // num_short_term_ref_pic_sets = 0
    push_bits(&mut sps_bits, 0, 1); // long_term_ref_pics_present_flag = 0
    push_bits(&mut sps_bits, 0, 1); // sps_temporal_mvp_enabled_flag = 0
    push_bits(&mut sps_bits, 0, 1); // strong_intra_smoothing_enabled_flag = 0
    push_bits(&mut sps_bits, 0, 1); // vui_parameters_present_flag = 0
    push_bits(&mut sps_bits, 0, 1); // sps_extension_present_flag = 0
    let mut sps_nal = vec![33 << 1, 1];
    sps_nal.extend_from_slice(&pack_rbsp_to_ebsp(&sps_bits));

    // 2. Minimal PPS (init_qp=26, deblocking disabled, no tiles/WPP/extensions).
    let mut pps_bits = Vec::new();
    push_ue(&mut pps_bits, 0); // pps_pic_parameter_set_id
    push_ue(&mut pps_bits, 0); // pps_seq_parameter_set_id
    push_bits(&mut pps_bits, 0, 1); // dependent_slice_segments_enabled_flag
    push_bits(&mut pps_bits, 0, 1); // output_flag_present_flag
    push_bits(&mut pps_bits, 0, 3); // num_extra_slice_header_bits
    push_bits(&mut pps_bits, 0, 1); // sign_data_hiding_enabled_flag
    push_bits(&mut pps_bits, 0, 1); // cabac_init_present_flag
    push_ue(&mut pps_bits, 0); // num_ref_idx_l0_default_active_minus1
    push_ue(&mut pps_bits, 0); // num_ref_idx_l1_default_active_minus1
    push_ue(&mut pps_bits, 0); // init_qp_minus26 = se(0) -> 0
    push_bits(&mut pps_bits, 0, 1); // constrained_intra_pred_flag
    push_bits(&mut pps_bits, 0, 1); // transform_skip_enabled_flag
    push_bits(&mut pps_bits, 0, 1); // cu_qp_delta_enabled_flag
    push_ue(&mut pps_bits, 0); // pps_cb_qp_offset = se(0) -> 0
    push_ue(&mut pps_bits, 0); // pps_cr_qp_offset = se(0) -> 0
    push_bits(&mut pps_bits, 0, 1); // pps_slice_chroma_qp_offsets_present_flag
    push_bits(&mut pps_bits, 0, 1); // weighted_pred_flag
    push_bits(&mut pps_bits, 0, 1); // weighted_bipred_flag
    push_bits(&mut pps_bits, 0, 1); // transquant_bypass_enabled_flag
    push_bits(&mut pps_bits, 0, 1); // tiles_enabled_flag
    push_bits(&mut pps_bits, 0, 1); // entropy_coding_sync_enabled_flag
    push_bits(&mut pps_bits, 0, 1); // pps_loop_filter_across_slices_enabled_flag
    push_bits(&mut pps_bits, 1, 1); // deblocking_filter_control_present_flag = 1
    push_bits(&mut pps_bits, 0, 1); // deblocking_filter_override_enabled_flag = 0
    push_bits(&mut pps_bits, 1, 1); // pps_deblocking_filter_disabled_flag = 1
    push_bits(&mut pps_bits, 0, 1); // pps_scaling_list_data_present_flag = 0
    push_bits(&mut pps_bits, 0, 1); // lists_modification_present_flag = 0
    push_ue(&mut pps_bits, 0); // log2_parallel_merge_level_minus2 = 0
    push_bits(&mut pps_bits, 0, 1); // slice_segment_header_extension_present_flag = 0
    push_bits(&mut pps_bits, 0, 1); // pps_extension_present_flag = 0
    let mut pps_nal = vec![34 << 1, 1];
    pps_nal.extend_from_slice(&pack_rbsp_to_ebsp(&pps_bits));

    // 3. Minimal IDR_W_RADL I-slice: header 0xAF + 2-byte zero-residual CABAC payload (0x23, 0x70).
    let idr_nal: [u8; 5] = [19 << 1, 1, 0xAF, 0x23, 0x70];
    let mut coded = Vec::with_capacity(4 + idr_nal.len());
    coded.extend_from_slice(&(idr_nal.len() as u32).to_be_bytes());
    coded.extend_from_slice(&idr_nal);

    // 4. Wrap in standard ISOBMFF HEIC boxes.
    let mut ftyp_body = Vec::new();
    ftyp_body.extend_from_slice(b"heic");
    ftyp_body.extend_from_slice(&0u32.to_be_bytes());
    ftyp_body.extend_from_slice(b"mif1heic");
    let ftyp = make_box(b"ftyp", &ftyp_body);

    let mut hdlr_body = Vec::new();
    hdlr_body.extend_from_slice(&0u32.to_be_bytes());
    hdlr_body.extend_from_slice(b"pict");
    hdlr_body.extend_from_slice(&[0u8; 13]);
    let hdlr = make_full_box(b"hdlr", 0, 0, &hdlr_body);

    let pitm = make_full_box(b"pitm", 0, 0, &1u16.to_be_bytes());

    let mut infe_body = Vec::new();
    infe_body.extend_from_slice(&1u16.to_be_bytes());
    infe_body.extend_from_slice(&0u16.to_be_bytes());
    infe_body.extend_from_slice(b"hvc1");
    infe_body.push(0);
    let infe = make_full_box(b"infe", 2, 0, &infe_body);

    let mut iinf_body = Vec::new();
    iinf_body.extend_from_slice(&1u16.to_be_bytes());
    iinf_body.extend_from_slice(&infe);
    let iinf = make_full_box(b"iinf", 0, 0, &iinf_body);

    let mut ispe_body = Vec::new();
    ispe_body.extend_from_slice(&16u32.to_be_bytes());
    ispe_body.extend_from_slice(&16u32.to_be_bytes());
    let ispe = make_full_box(b"ispe", 0, 0, &ispe_body);

    // hvcC with SPS + PPS parameter arrays.
    let mut hvcc_body = vec![1]; // configurationVersion = 1
    hvcc_body.extend_from_slice(&[0u8; 12]); // profile_space..level_idc
    hvcc_body.extend_from_slice(&[0xF0, 0x00]); // min_spatial_segmentation_idc
    hvcc_body.push(0xFC); // parallelismType
    hvcc_body.push(0xFC); // chromaFormat = 0 (monochrome)
    hvcc_body.push(0xF8); // bitDepthLumaMinus8 = 0
    hvcc_body.push(0xF8); // bitDepthChromaMinus8 = 0
    hvcc_body.extend_from_slice(&0u16.to_be_bytes()); // avgFrameRate
    hvcc_body.push(0x03); // lengthSizeMinusOne = 3 (4-byte NAL length prefix)
    hvcc_body.push(2); // numOfArrays = 2 (SPS, PPS)
    for (nal_type, nal) in [(33u8, &sps_nal), (34u8, &pps_nal)] {
        hvcc_body.push(0x80 | nal_type);
        hvcc_body.extend_from_slice(&1u16.to_be_bytes()); // numNalus
        hvcc_body.extend_from_slice(&(nal.len() as u16).to_be_bytes());
        hvcc_body.extend_from_slice(nal);
    }
    let hvcc = make_box(b"hvcC", &hvcc_body);

    let mut ipco_body = Vec::new();
    ipco_body.extend_from_slice(&ispe);
    ipco_body.extend_from_slice(&hvcc);
    let ipco = make_box(b"ipco", &ipco_body);

    let mut ipma_body = Vec::new();
    ipma_body.extend_from_slice(&1u32.to_be_bytes()); // entry_count = 1
    ipma_body.extend_from_slice(&1u16.to_be_bytes()); // item_id = 1
    ipma_body.push(2); // association_count = 2
    ipma_body.push(1); // ispe
    ipma_body.push(0x80 | 2); // essential hvcC
    let ipma = make_full_box(b"ipma", 0, 0, &ipma_body);

    let mut iprp_body = Vec::new();
    iprp_body.extend_from_slice(&ipco);
    iprp_body.extend_from_slice(&ipma);
    let iprp = make_box(b"iprp", &iprp_body);

    let idat = make_box(b"idat", &coded);

    let mut iloc_body = Vec::new();
    iloc_body.push(0x44); // offset_size=4, length_size=4
    iloc_body.push(0x00); // base_offset_size=0, index_size=0
    iloc_body.extend_from_slice(&1u16.to_be_bytes());
    iloc_body.extend_from_slice(&1u16.to_be_bytes());
    iloc_body.extend_from_slice(&1u16.to_be_bytes()); // construction_method = 1 (idat)
    iloc_body.extend_from_slice(&0u16.to_be_bytes());
    iloc_body.extend_from_slice(&1u16.to_be_bytes());
    iloc_body.extend_from_slice(&0u32.to_be_bytes());
    iloc_body.extend_from_slice(&(coded.len() as u32).to_be_bytes());
    let iloc = make_full_box(b"iloc", 1, 0, &iloc_body);

    let mut meta_children = Vec::new();
    meta_children.extend_from_slice(&hdlr);
    meta_children.extend_from_slice(&pitm);
    meta_children.extend_from_slice(&iinf);
    meta_children.extend_from_slice(&iprp);
    meta_children.extend_from_slice(&iloc);
    meta_children.extend_from_slice(&idat);
    let meta = make_full_box(b"meta", 0, 0, &meta_children);

    let mut out = Vec::with_capacity(ftyp.len() + meta.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&meta);
    out
}

#[test]
fn format_mapping_and_magic_sniffing_cover_modern_and_apng_formats() {
    assert_eq!(Format::from_extension("avif"), Some(Format::Avif));
    assert_eq!(Format::from_extension("AVIS"), Some(Format::Avif));
    assert_eq!(Format::from_extension("heic"), Some(Format::Heif));
    assert_eq!(Format::from_extension("heif"), Some(Format::Heif));
    assert_eq!(Format::from_extension("hif"), Some(Format::Heif));
    assert_eq!(Format::from_extension("jxl"), Some(Format::Jxl));
    assert_eq!(Format::from_extension("apng"), Some(Format::Png));

    assert_eq!(Format::from_mime("image/avif"), Some(Format::Avif));
    assert_eq!(Format::from_mime("image/heic"), Some(Format::Heif));
    assert_eq!(Format::from_mime("image/heif"), Some(Format::Heif));
    assert_eq!(Format::from_mime("image/jxl"), Some(Format::Jxl));
    assert_eq!(Format::from_mime("image/apng"), Some(Format::Png));

    // JXL naked & container signatures.
    assert_eq!(
        sniff_modern_format(SAMPLE_JXL_CODESTREAM),
        Some(Format::Jxl)
    );
    let jxl_container = [
        0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
    ];
    assert_eq!(sniff_modern_format(&jxl_container), Some(Format::Jxl));

    // ISOBMFF ftyp major and compatible brands.
    let ftyp_avis = make_box(b"ftyp", b"mif1\x00\x00\x00\x00miafavis");
    assert_eq!(sniff_modern_format(&ftyp_avis), Some(Format::Avif));
    let ftyp_heix = make_box(b"ftyp", b"mif1\x00\x00\x00\x00heix");
    assert_eq!(sniff_modern_format(&ftyp_heix), Some(Format::Heif));
    let ftyp_mp4 = make_box(b"ftyp", b"isom\x00\x00\x00\x00mp42");
    assert_eq!(sniff_modern_format(&ftyp_mp4), None);
}

#[test]
fn unpremultiply_rgba8_handles_transparent_half_alpha_opaque_and_clamping() {
    let mut pixels = [
        50, 100, 150, 0, // fully transparent -> zeroed
        64, 128, 32, 128, // half alpha -> doubled (128, 255, 64)
        10, 20, 30, 255, // opaque -> unchanged
        200, 200, 200, 100, // out-of-range premultiplied -> clamped to 255
    ];
    unpremultiply_rgba8(&mut pixels);
    assert_eq!(&pixels[0..4], &[0, 0, 0, 0]);
    assert_eq!(&pixels[4..8], &[128, 255, 64, 128]);
    assert_eq!(&pixels[8..12], &[10, 20, 30, 255]);
    assert_eq!(&pixels[12..16], &[255, 255, 255, 100]);
}

#[test]
fn decodes_and_inspects_avif_end_to_end() {
    let avif = build_sample_avif();
    assert_eq!(Format::sniff(&avif, None), Some(Format::Avif));

    let meta = inspect_bytes(&avif, Format::Avif, Some(avif.len() as u64)).expect("inspect avif");
    assert_eq!(meta.technical.format, Format::Avif);
    assert_eq!((meta.technical.width, meta.technical.height), (1, 1));
    assert_eq!(meta.technical.orientation, 1);

    let cancel = CancellationToken::new();
    let origin = Origin::Memory {
        kind: MemoryOrigin::Stdin,
        bytes: Arc::from(avif.as_slice()),
        format_hint: None,
    };
    let decoded = decode_origin(&origin, DecodeLimits::default(), &cancel).expect("decode avif");
    assert_eq!(decoded.format, Format::Avif);
    assert_eq!(decoded.rgba.dimensions(), (1, 1));
    assert_eq!(decoded.rgba.get_pixel(0, 0)[3], 255);
    assert!(!decoded.is_preview_downscaled);

    // Enforce dimension limits and cancellation.
    let err = decode_origin(
        &origin,
        DecodeLimits {
            max_edge_px: 0,
            ..DecodeLimits::default()
        },
        &cancel,
    )
    .expect_err("should reject over-limit AVIF");
    assert!(matches!(err, Error::DimensionsTooLarge { .. }));

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        decode_origin(&origin, DecodeLimits::default(), &cancelled),
        Err(Error::Cancelled)
    ));

    #[cfg(feature = "file-inspection")]
    {
        let thumb = crate::service::image::decode::decode_modern_thumbnail_bytes(
            &avif,
            None,
            256,
            64 * 1024 * 1024,
        )
        .expect("avif thumbnail recognized")
        .expect("avif thumbnail decoded");
        assert_eq!(thumb.image.dimensions(), (1, 1));
    }
}

#[test]
fn decodes_and_inspects_jxl_end_to_end() {
    assert_eq!(
        Format::sniff(SAMPLE_JXL_CODESTREAM, None),
        Some(Format::Jxl)
    );

    let meta = inspect_bytes(
        SAMPLE_JXL_CODESTREAM,
        Format::Jxl,
        Some(SAMPLE_JXL_CODESTREAM.len() as u64),
    )
    .expect("inspect jxl");
    assert_eq!(meta.technical.format, Format::Jxl);
    assert!(meta.technical.width > 0 && meta.technical.height > 0);
    assert_eq!(meta.technical.orientation, 1);

    let cancel = CancellationToken::new();
    let origin = Origin::Memory {
        kind: MemoryOrigin::Stdin,
        bytes: Arc::from(SAMPLE_JXL_CODESTREAM),
        format_hint: None,
    };
    let decoded = decode_origin(&origin, DecodeLimits::default(), &cancel).expect("decode jxl");
    assert_eq!(decoded.format, Format::Jxl);
    assert_eq!(
        decoded.rgba.dimensions(),
        (meta.technical.width, meta.technical.height)
    );
    assert!(!decoded.is_preview_downscaled);

    #[cfg(feature = "file-inspection")]
    {
        let thumb = crate::service::image::decode::decode_modern_thumbnail_bytes(
            SAMPLE_JXL_CODESTREAM,
            None,
            256,
            64 * 1024 * 1024,
        )
        .expect("jxl thumbnail recognized")
        .expect("jxl thumbnail decoded");
        assert_eq!(thumb.image.dimensions(), decoded.rgba.dimensions());
    }
}

#[test]
fn decodes_and_inspects_heif_end_to_end() {
    let heic = build_sample_heic();
    assert_eq!(Format::sniff(&heic, None), Some(Format::Heif));

    let meta = inspect_bytes(&heic, Format::Heif, Some(heic.len() as u64)).expect("inspect heic");
    assert_eq!(meta.technical.format, Format::Heif);
    assert_eq!((meta.technical.width, meta.technical.height), (16, 16));
    assert_eq!(meta.technical.orientation, 1);
    assert_eq!(meta.technical.color_type, "L8");

    let cancel = CancellationToken::new();
    let origin = Origin::Memory {
        kind: MemoryOrigin::Stdin,
        bytes: Arc::from(heic.as_slice()),
        format_hint: None,
    };
    let decoded = decode_origin(&origin, DecodeLimits::default(), &cancel).expect("decode heic");
    assert_eq!(decoded.format, Format::Heif);
    assert_eq!(decoded.rgba.dimensions(), (16, 16));
    // Planar intra prediction with zero residual yields Y=128; default limited-range (16..=235)
    // luma expands to full-range RGB: round((128 - 16) * 255 / 219) = 130.
    assert_eq!(
        *decoded.rgba.get_pixel(0, 0),
        image::Rgba([130, 130, 130, 255])
    );
    assert_eq!(
        *decoded.rgba.get_pixel(15, 15),
        image::Rgba([130, 130, 130, 255])
    );

    #[cfg(feature = "file-inspection")]
    {
        let thumb = crate::service::image::decode::decode_modern_thumbnail_bytes(
            &heic,
            None,
            8,
            64 * 1024 * 1024,
        )
        .expect("heic thumbnail recognized")
        .expect("heic thumbnail decoded");
        assert_eq!(thumb.image.dimensions(), (8, 8));
    }
}

#[test]
fn malformed_modern_payloads_return_codec_errors_without_panicking() {
    let garbage = b"not-a-valid-modern-image-stream-0123456789";
    for (format, name) in [
        (Format::Avif, "AVIF"),
        (Format::Heif, "HEIF"),
        (Format::Jxl, "JXL"),
    ] {
        let err = inspect_bytes(garbage, format, None).expect_err("garbage must fail");
        assert!(
            matches!(err, Error::Codec { format: f, .. } if f == name),
            "unexpected error for {name}: {err:?}"
        );
    }
}
