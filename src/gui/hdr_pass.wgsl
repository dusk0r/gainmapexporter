struct HdrUniforms {
    view_mode: u32,
    tone_mapper: u32,
    is_hdr_surface: u32,
    split_pos: f32,

    exposure_ev: f32,
    contrast: f32,
    highlights: f32,
    shadows: f32,

    saturation: f32,
    vibrance: f32,
    highlight_hue_preserve: f32,
    white_point: f32,

    hdr_headroom: f32,
    sim_headroom_ev: f32,
    gm_offset: f32,
    flags: u32,

    uv_rect: vec4<f32>, // (uv_min_x, uv_min_y, uv_max_x, uv_max_y)
    curve_lut: array<vec4<f32>, 64>,
};

struct GpuMaskEntry {
    kind: u32,
    flags: u32,
    layer_idx: u32,
    opacity: f32,

    start_end: vec4<f32>,

    exposure_ev: f32,
    highlights: f32,
    shadows: f32,
    contrast: f32,

    vibrance: f32,
    saturation: f32,
    _pad0: f32,
    _pad1: f32,
};

struct MaskUniforms {
    mask_count: u32,
    overlay_index: i32,
    aspect: f32,
    _pad: f32,
    masks: array<GpuMaskEntry, 8>,
};

@group(0) @binding(0) var<uniform> u: HdrUniforms;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var hdr_sampler: sampler;
@group(0) @binding(3) var<uniform> masks_u: MaskUniforms;
@group(0) @binding(4) var mask_tex: texture_2d_array<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) screen_uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 6>(
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>(-1.0, -1.0),
    );
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(positions[idx], 0.0, 1.0);
    out.screen_uv = uvs[idx];
    return out;
}

fn linear_to_srgb_ch(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if x <= 0.0031308 {
        return 12.92 * x;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn srgb_to_linear_ch(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if x <= 0.04045 {
        return x / 12.92;
    }
    return pow((x + 0.055) / 1.055, 2.4);
}

fn sample_curve(x: f32) -> f32 {
    let f = clamp(x, 0.0, 1.0) * 255.0;
    let i0 = min(u32(floor(f)), 255u);
    let i1 = min(i0 + 1u, 255u);
    let frac = f - f32(i0);
    let v0 = u.curve_lut[i0 / 4u][i0 % 4u];
    let v1 = u.curve_lut[i1 / 4u][i1 % 4u];
    return mix(v0, v1, frac);
}

fn tonemap_pbr_neutral(col_in: vec3<f32>) -> vec3<f32> {
    let start_c = 0.76;
    let desat = 0.15;
    let x = min(min(col_in.r, col_in.g), col_in.b);
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    var col = max(col_in - vec3<f32>(offset), vec3<f32>(0.0));
    let peak = max(max(col.r, col.g), col.b);
    if peak < start_c {
        return col;
    }
    let d = 1.0 - start_c;
    let new_peak = 1.0 - d * d / (peak + d - start_c);
    col = col * (new_peak / max(peak, 1e-6));
    let g = 1.0 - 1.0 / (desat * (peak - new_peak) + 1.0);
    return mix(col, vec3<f32>(new_peak), g);
}

fn tonemap_aces(x_in: vec3<f32>) -> vec3<f32> {
    let x = max(x_in, vec3<f32>(0.0));
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn tonemap_reinhard_per_ch(rgb: vec3<f32>, wp: f32) -> vec3<f32> {
    let x = max(rgb, vec3<f32>(0.0));
    let wp2 = max(wp, 1.01) * max(wp, 1.01);
    return clamp(x * (vec3<f32>(1.0) + x / wp2) / (vec3<f32>(1.0) + x), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn tonemap_reinhard_lum(rgb: vec3<f32>, wp: f32) -> vec3<f32> {
    let y = max(dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0);
    if y <= 1e-6 {
        return vec3<f32>(0.0);
    }
    let wp2 = max(wp, 1.01) * max(wp, 1.01);
    let y_out = y * (1.0 + y / wp2) / (1.0 + y);
    return clamp(rgb * (y_out / y), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn tonemap_agx(rgb: vec3<f32>) -> vec3<f32> {
    let inset = vec3<f32>(
        0.842479 * rgb.r + 0.078434 * rgb.g + 0.079224 * rgb.b,
        0.042328 * rgb.r + 0.878469 * rgb.g + 0.079166 * rgb.b,
        0.042376 * rgb.r + 0.078434 * rgb.g + 0.879143 * rgb.b,
    );
    let lv = clamp((log2(max(inset, vec3<f32>(1e-6))) + 10.0) / 16.5, vec3<f32>(0.0), vec3<f32>(1.0));
    let x2 = lv * lv;
    let x4 = x2 * x2;
    let sig = clamp(15.5 * x4 * x2 - 40.14 * x4 * lv + 31.96 * x4 - 6.868 * x2 * lv + 0.4298 * x2 + 0.1191 * lv - 0.00232, vec3<f32>(0.0), vec3<f32>(1.0));
    let lin = pow(sig, vec3<f32>(2.2));
    return clamp(vec3<f32>(
        1.196879 * lin.r - 0.098021 * lin.g - 0.099030 * lin.b,
        -0.052897 * lin.r + 1.151903 * lin.g - 0.098961 * lin.b,
        -0.052972 * lin.r - 0.098043 * lin.g + 1.151074 * lin.b,
    ), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn eval_tm_raw(v: vec3<f32>, wp: f32) -> vec3<f32> {
    if u.tone_mapper == 0u {
        return tonemap_pbr_neutral(v);
    } else if u.tone_mapper == 1u {
        return tonemap_reinhard_per_ch(v, wp);
    } else if u.tone_mapper == 2u {
        return tonemap_aces(v);
    } else if u.tone_mapper == 3u {
        return tonemap_agx(v);
    }
    return clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn sample_mask_raw(m: GpuMaskEntry, uv: vec2<f32>) -> f32 {
    if m.kind == 0u {
        // Analytical linear gradient with aspect-correct perpendicular isolines
        let a = vec2<f32>(m.start_end.x * masks_u.aspect, m.start_end.y);
        let b = vec2<f32>(m.start_end.z * masks_u.aspect, m.start_end.w);
        let d = b - a;
        let len2 = dot(d, d);
        if len2 <= 1e-8 {
            return 0.0;
        }
        let p = vec2<f32>(uv.x * masks_u.aspect, uv.y) - a;
        let t = clamp(dot(p, d) / len2, 0.0, 1.0);
        let s = t * t * (3.0 - 2.0 * t);
        return 1.0 - s;
    } else {
        return textureSampleLevel(mask_tex, hdr_sampler, uv, i32(m.layer_idx), 0.0).r;
    }
}

fn sample_mask_weight(m: GpuMaskEntry, uv: vec2<f32>, ignore_enabled: bool) -> f32 {
    if !ignore_enabled && (m.flags & 1u) == 0u {
        return 0.0;
    }
    if m.opacity <= 1e-4 {
        return 0.0;
    }
    let raw = sample_mask_raw(m, uv);
    let val = select(raw, 1.0 - raw, (m.flags & 2u) != 0u);
    return clamp(val * m.opacity, 0.0, 1.0);
}

fn eval_sdr_linear(hdr_rgb: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let luma_w = vec3<f32>(0.2126, 0.7152, 0.0722);

    var eff_exposure = u.exposure_ev;
    var eff_highlights = u.highlights;
    var eff_shadows = u.shadows;
    var eff_contrast = u.contrast;
    var eff_vibrance = u.vibrance;
    var eff_saturation = u.saturation;

    if masks_u.mask_count > 0u {
        let count = min(masks_u.mask_count, 8u);
        for (var i = 0u; i < count; i = i + 1u) {
            let m = masks_u.masks[i];
            let w = sample_mask_weight(m, uv, false);
            if w > 1e-4 {
                eff_exposure = eff_exposure + w * m.exposure_ev;
                eff_highlights = eff_highlights + w * m.highlights;
                eff_shadows = eff_shadows + w * m.shadows;
                eff_contrast = eff_contrast + w * m.contrast;
                eff_vibrance = eff_vibrance + w * m.vibrance;
                eff_saturation = eff_saturation + w * m.saturation;
            }
        }
        eff_exposure = clamp(eff_exposure, -8.0, 8.0);
        eff_highlights = clamp(eff_highlights, -1.5, 1.5);
        eff_shadows = clamp(eff_shadows, -1.5, 1.5);
        eff_contrast = clamp(eff_contrast, 0.25, 3.0);
        eff_vibrance = clamp(eff_vibrance, -1.5, 1.5);
        eff_saturation = clamp(eff_saturation, 0.0, 3.0);
    }

    var c = max(hdr_rgb * pow(2.0, eff_exposure), vec3<f32>(0.0));

    if abs(eff_shadows) > 1e-4 || abs(eff_highlights) > 1e-4 {
        let y = max(dot(c, luma_w), 1e-6);
        let sw = 1.0 / (1.0 + y * 5.0);
        let hw = y / (y + 0.6);
        let adj = eff_shadows * 1.5 * sw * sw + eff_highlights * 1.5 * hw * hw;
        c = c * pow(2.0, adj);
    }

    if abs(eff_contrast - 1.0) > 1e-4 {
        let pivot = 0.18;
        c = vec3<f32>(
            select(0.0, pivot * pow(c.r / pivot, eff_contrast), c.r > 1e-6),
            select(0.0, pivot * pow(c.g / pivot, eff_contrast), c.g > 1e-6),
            select(0.0, pivot * pow(c.b / pivot, eff_contrast), c.b > 1e-6),
        );
    }

    let wp = max(u.white_point, 1.05);
    let keep = clamp(u.highlight_hue_preserve, 0.0, 1.0);
    var mapped: vec3<f32>;
    if u.tone_mapper == 4u {
        mapped = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    } else {
        let wp_norm = max(eval_tm_raw(vec3<f32>(wp), wp).g, 0.25);
        let ch_mapped = clamp(eval_tm_raw(c, wp) / wp_norm, vec3<f32>(0.0), vec3<f32>(1.0));
        if keep <= 1e-4 {
            mapped = ch_mapped;
        } else {
            let y = max(dot(c, luma_w), 0.0);
            var lum_mapped = vec3<f32>(0.0);
            if y > 1e-6 {
                if u.tone_mapper == 1u {
                    lum_mapped = tonemap_reinhard_lum(c, wp);
                } else {
                    let y_out = clamp(eval_tm_raw(vec3<f32>(y), wp).g / wp_norm, 0.0, 1.0);
                    lum_mapped = clamp(c * (y_out / y), vec3<f32>(0.0), vec3<f32>(1.0));
                }
            }
            mapped = mix(ch_mapped, lum_mapped, keep);
        }
    }

    if abs(eff_saturation - 1.0) > 1e-4 || abs(eff_vibrance) > 1e-4 {
        let y = dot(mapped, luma_w);
        let max_c = max(max(mapped.r, mapped.g), mapped.b);
        let min_c = min(min(mapped.r, mapped.g), mapped.b);
        let cur_sat = clamp(max_c - min_c, 0.0, 1.0);
        let vib_mul = max(1.0 + eff_vibrance * (1.0 - min(1.0, cur_sat * 1.6)), 0.0);
        let tot_sat = eff_saturation * vib_mul;
        mapped = clamp(vec3<f32>(y) + (mapped - vec3<f32>(y)) * tot_sat, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    let cr = srgb_to_linear_ch(sample_curve(linear_to_srgb_ch(mapped.r)));
    let cg = srgb_to_linear_ch(sample_curve(linear_to_srgb_ch(mapped.g)));
    let cb = srgb_to_linear_ch(sample_curve(linear_to_srgb_ch(mapped.b)));
    return vec3<f32>(cr, cg, cb);
}

fn apply_sim_headroom(hdr_rgb: vec3<f32>, sdr_rgb: vec3<f32>) -> vec3<f32> {
    if u.sim_headroom_ev < 0.0 {
        return hdr_rgb;
    }
    let w = clamp(u.sim_headroom_ev / max(u.hdr_headroom, 0.01), 0.0, 1.0);
    if w >= 0.999 {
        return hdr_rgb;
    }
    if w <= 0.001 {
        return sdr_rgb;
    }
    let off = vec3<f32>(u.gm_offset);
    let h_pos = max(hdr_rgb, vec3<f32>(0.0));
    let ratio = max((h_pos + off) / (sdr_rgb + off), vec3<f32>(1e-4));
    return max((sdr_rgb + off) * exp2(w * log2(ratio)) - off, vec3<f32>(0.0));
}

fn apply_clipping_zebra(sdr_lin: vec3<f32>) -> vec3<f32> {
    if (u.flags & 1u) == 0u {
        return sdr_lin;
    }
    let sr = linear_to_srgb_ch(sdr_lin.r);
    let sg = linear_to_srgb_ch(sdr_lin.g);
    let sb = linear_to_srgb_ch(sdr_lin.b);
    let hi = max(max(sr, sg), sb);
    if hi >= 0.996 {
        return vec3<f32>(1.0, 0.06, 0.08);
    }
    if hi <= 0.004 {
        return vec3<f32>(0.06, 0.22, 1.0);
    }
    return sdr_lin;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let sbs_vertical = (u.flags & 2u) != 0u;
    var uv: vec2<f32>;
    var sbs_is_hdr = true;

    if u.view_mode == 3u {
        // Side-by-Side (synchronized UV in both halves)
        if !sbs_vertical {
            if abs(in.screen_uv.x - 0.5) < 0.002 {
                return vec4<f32>(0.45, 0.45, 0.50, 1.0);
            }
            sbs_is_hdr = in.screen_uv.x < 0.5;
            let lx = select((in.screen_uv.x - 0.5) * 2.0, in.screen_uv.x * 2.0, sbs_is_hdr);
            uv = mix(u.uv_rect.xy, u.uv_rect.zw, vec2<f32>(lx, in.screen_uv.y));
        } else {
            if abs(in.screen_uv.y - 0.5) < 0.0025 {
                return vec4<f32>(0.45, 0.45, 0.50, 1.0);
            }
            sbs_is_hdr = in.screen_uv.y < 0.5;
            let ly = select((in.screen_uv.y - 0.5) * 2.0, in.screen_uv.y * 2.0, sbs_is_hdr);
            uv = mix(u.uv_rect.xy, u.uv_rect.zw, vec2<f32>(in.screen_uv.x, ly));
        }
    } else {
        uv = mix(u.uv_rect.xy, u.uv_rect.zw, in.screen_uv);
    }

    if uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return vec4<f32>(0.012, 0.012, 0.015, 1.0);
    }

    let hdr_raw = textureSample(hdr_tex, hdr_sampler, uv).rgb;
    let sdr_rgb = eval_sdr_linear(max(hdr_raw, vec3<f32>(0.0)), uv);
    let hdr_disp = apply_sim_headroom(hdr_raw, sdr_rgb);
    var sdr_disp = apply_clipping_zebra(sdr_rgb);
    let luma_w = vec3<f32>(0.2126, 0.7152, 0.0722);

    // Optional rubylith overlay for the currently selected mask
    var mask_ov = 0.0;
    if masks_u.overlay_index >= 0 && u32(masks_u.overlay_index) < min(masks_u.mask_count, 8u) {
        let ov_m = masks_u.masks[u32(masks_u.overlay_index)];
        mask_ov = sample_mask_weight(ov_m, uv, true);
    }
    if mask_ov > 1e-3 {
        sdr_disp = mix(sdr_disp, vec3<f32>(0.92, 0.08, 0.12), mask_ov * 0.45);
    }

    var out_lin: vec3<f32>;
    if u.view_mode == 0u {
        out_lin = select(hdr_disp, mix(hdr_disp, vec3<f32>(0.92, 0.08, 0.12), mask_ov * 0.45), mask_ov > 1e-3);
    } else if u.view_mode == 1u {
        out_lin = sdr_disp;
    } else if u.view_mode == 2u {
        // Split Curtain: left = HDR, right = SDR
        if abs(in.screen_uv.x - u.split_pos) < 0.0022 {
            return vec4<f32>(0.90, 0.90, 0.96, 1.0);
        }
        out_lin = select(sdr_disp, hdr_disp, in.screen_uv.x < u.split_pos);
    } else if u.view_mode == 3u {
        out_lin = select(sdr_disp, hdr_disp, sbs_is_hdr);
    } else if u.view_mode == 4u {
        // Live Gain Map preview (log2 ratio between HDR and SDR)
        let y_h = max(dot(max(hdr_raw, vec3<f32>(0.0)), luma_w), 0.0);
        let y_s = max(dot(sdr_rgb, luma_w), 0.0);
        let g = log2(max((y_h + u.gm_offset) / (y_s + u.gm_offset), 1e-4));
        let span = max(u.hdr_headroom, 0.5);
        let norm = clamp((g + 0.5) / (span + 0.5), 0.0, 1.0);
        let v = srgb_to_linear_ch(norm);
        out_lin = vec3<f32>(v);
    } else {
        // Headroom highlight (> 1.0 SDR white pops in warm amber/magenta over dimmed grayscale)
        let y_h = max(dot(max(hdr_raw, vec3<f32>(0.0)), luma_w), 0.0);
        if y_h <= 1.001 {
            let g = clamp(y_h, 0.0, 1.0) * 0.20;
            out_lin = vec3<f32>(g);
        } else {
            let t = clamp(log2(y_h) / max(u.hdr_headroom, 0.5), 0.0, 1.0);
            out_lin = mix(vec3<f32>(1.0, 0.55, 0.05), vec3<f32>(1.0, 0.1, 0.55), t);
        }
    }

    if u.is_hdr_surface == 0u {
        out_lin = clamp(out_lin, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return vec4<f32>(out_lin, 1.0);
}
