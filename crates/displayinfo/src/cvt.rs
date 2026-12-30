// Ported from libdisplay-info 0.3.0 (MIT):
//   cvt.c
//   include/libdisplay-info/cvt.h
// See LICENSES/libdisplay-info-MIT.txt.
//
// VESA Coordinated Video Timings.

/// The reduced blanking version (`enum di_cvt_reduced_blanking_version`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum CvtReducedBlankingVersion {
    /// No reduced blanking (standard CRT blanking).
    #[default]
    None,
    V1,
    V2,
    V3,
}

/// Options for [`compute`] (`struct di_cvt_options`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CvtOptions {
    pub red_blank_ver: CvtReducedBlankingVersion,
    /// Active horizontal pixels.
    pub h_pixels: i32,
    /// Active vertical lines.
    pub v_lines: i32,
    /// Required refresh rate in Hz.
    pub ip_freq_rqd: f64,
    /// Video optimized (reduced blanking V2 only).
    pub video_opt: bool,
    /// Minimum vertical blanking time in microseconds (reduced blanking V3).
    pub vblank: f64,
    /// Additional horizontal blanking pixels (reduced blanking V3).
    pub additional_hblank: i32,
    /// Early VSync required (reduced blanking V3).
    pub early_vsync_rqd: bool,
    /// Interlaced mode required.
    pub int_rqd: bool,
    /// Margins required.
    pub margins_rqd: bool,
}

/// The computed timing (`struct di_cvt_timing`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CvtTiming {
    pub act_pixel_freq: f64,
    pub total_active_pixels: f64,
    pub v_lines_rnd: f64,
    pub h_front_porch: f64,
    pub h_sync: f64,
    pub h_back_porch: f64,
    pub v_front_porch: f64,
    pub v_sync: f64,
    pub v_back_porch: f64,
    pub act_frame_rate: f64,
}

const MARGIN_PERC: f64 = 1.8;
const MIN_VSYNC_BP: f64 = 550.0;
const MIN_V_PORCH: f64 = 3.0;
const MIN_V_BPORCH: f64 = 7.0;
const FIXED_V_BPORCH: f64 = 6.0;
const C_PRIME: f64 = 30.0;
const M_PRIME: f64 = 300.0;
const RB_MIN_VBLANK: f64 = 460.0;

/// `di_cvt_compute()`.
pub fn compute(options: &CvtOptions) -> CvtTiming {
    use CvtReducedBlankingVersion as Rb;

    let rb = options.red_blank_ver;
    let h_pixels = f64::from(options.h_pixels);
    let v_lines = f64::from(options.v_lines);

    let cell_gran = if rb == Rb::V2 { 1.0 } else { 8.0 };
    let h_pixels_rnd = (h_pixels / cell_gran).floor() * cell_gran;
    let v_lines_rnd = if options.int_rqd {
        (v_lines / 2.0).floor()
    } else {
        v_lines
    };
    let hor_margin = if options.margins_rqd {
        ((h_pixels_rnd * MARGIN_PERC / 100.0) / cell_gran).floor() * cell_gran
    } else {
        0.0
    };
    let vert_margin = if options.margins_rqd {
        (MARGIN_PERC / 100.0 * v_lines_rnd).floor()
    } else {
        0.0
    };
    let interlace = if options.int_rqd { 0.5 } else { 0.0 };
    let total_active_pixels = h_pixels_rnd + hor_margin * 2.0;
    let v_field_rate_rqd = if options.int_rqd {
        options.ip_freq_rqd * 2.0
    } else {
        options.ip_freq_rqd
    };

    let clock_step = if rb >= Rb::V2 { 0.001 } else { 0.25 };
    let mut h_blank = if rb == Rb::V1 { 160.0 } else { 80.0 };
    let rb_v_fporch = if rb == Rb::V1 { 3.0 } else { 1.0 };
    let refresh_multiplier = if rb == Rb::V2 && options.video_opt {
        1000.0 / 1001.0
    } else {
        1.0
    };
    let mut rb_min_vblank = if rb == Rb::V3 {
        options.vblank
    } else {
        RB_MIN_VBLANK
    };
    if rb_min_vblank < RB_MIN_VBLANK {
        rb_min_vblank = RB_MIN_VBLANK;
    }
    let mut h_sync = 32.0;

    if rb == Rb::V3 {
        let additional_hblank = f64::from(options.additional_hblank.clamp(0, 120));
        h_blank += additional_hblank;
    }

    // Integer arithmetic, as upstream: the aspect ratio detection truncates.
    let mut v_sync = if (options.v_lines * 4 / 3) == options.h_pixels {
        4.0
    } else if (options.v_lines * 16 / 9) == options.h_pixels {
        5.0
    } else if (options.v_lines * 16 / 10) == options.h_pixels {
        6.0
    } else if (options.v_lines % 4 == 0 && (options.v_lines * 5 / 4) == options.h_pixels)
        || (options.v_lines * 15 / 9) == options.h_pixels
    {
        7.0
    } else {
        // Custom
        10.0
    };
    if rb >= Rb::V2 {
        v_sync = 8.0;
    }

    let v_sync_bp;
    let v_blank;
    let total_v_lines;
    let total_pixels;
    let pixel_freq;

    if rb == Rb::None {
        let h_period_est = (1.0 / v_field_rate_rqd - MIN_VSYNC_BP / 1_000_000.0)
            / (v_lines_rnd + vert_margin * 2.0 + MIN_V_PORCH + interlace)
            * 1_000_000.0;
        let mut sync_bp = (MIN_VSYNC_BP / h_period_est).floor() + 1.0;
        if sync_bp < v_sync + MIN_V_BPORCH {
            sync_bp = v_sync + MIN_V_BPORCH;
        }
        v_sync_bp = sync_bp;
        v_blank = v_sync_bp + MIN_V_PORCH;
        total_v_lines = v_lines_rnd + vert_margin * 2.0 + v_sync_bp + interlace + MIN_V_PORCH;
        let mut ideal_duty_cycle = C_PRIME - M_PRIME * h_period_est / 1000.0;
        if ideal_duty_cycle < 20.0 {
            ideal_duty_cycle = 20.0;
        }
        h_blank = (total_active_pixels * ideal_duty_cycle
            / (100.0 - ideal_duty_cycle)
            / (2.0 * cell_gran))
            .floor()
            * 2.0
            * cell_gran;
        total_pixels = total_active_pixels + h_blank;
        h_sync = (total_pixels * 0.08 / cell_gran).floor() * cell_gran;
        pixel_freq = (total_pixels / h_period_est / clock_step).floor() * clock_step;
    } else {
        let h_period_est =
            (1_000_000.0 / v_field_rate_rqd - rb_min_vblank) / (v_lines_rnd + vert_margin * 2.0);
        let vbi_lines = (rb_min_vblank / h_period_est).floor() + 1.0;
        let mut rb_v_bporch = if rb == Rb::V1 {
            MIN_V_BPORCH
        } else {
            FIXED_V_BPORCH
        };
        let rb_min_vbi = rb_v_fporch + v_sync + rb_v_bporch;
        v_blank = if vbi_lines < rb_min_vbi {
            rb_min_vbi
        } else {
            vbi_lines
        };
        total_v_lines = v_blank + v_lines_rnd + vert_margin * 2.0 + interlace;
        if rb == Rb::V3 && options.early_vsync_rqd {
            rb_v_bporch = (vbi_lines / 2.0).floor();
        }
        v_sync_bp = if rb == Rb::V1 {
            v_blank - rb_v_fporch
        } else {
            v_sync + rb_v_bporch
        };
        total_pixels = h_blank + total_active_pixels;
        let freq = v_field_rate_rqd * total_v_lines * total_pixels * refresh_multiplier;
        pixel_freq = if rb == Rb::V3 {
            (freq / 1_000_000.0 / clock_step).ceil() * clock_step
        } else {
            (freq / 1_000_000.0 / clock_step).floor() * clock_step
        };
    }

    let h_front_porch = if rb >= Rb::V2 {
        8.0
    } else {
        (h_blank / 2.0) - h_sync
    };
    let v_back_porch = v_sync_bp - v_sync;

    let act_h_freq = 1000.0 * pixel_freq / total_pixels;

    CvtTiming {
        act_pixel_freq: pixel_freq,
        total_active_pixels,
        v_lines_rnd,
        h_front_porch,
        h_sync,
        h_back_porch: h_blank - h_front_porch - h_sync,
        v_front_porch: v_blank - v_back_porch - v_sync,
        v_back_porch,
        v_sync,
        act_frame_rate: 1000.0 * act_h_freq / total_v_lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_blanking_1920x1080_60() {
        let t = compute(&CvtOptions {
            h_pixels: 1920,
            v_lines: 1080,
            ip_freq_rqd: 60.0,
            ..Default::default()
        });
        // VESA CVT 1.2 example values for 1920x1080@60 with standard blanking.
        assert!((t.act_pixel_freq - 173.0).abs() < 1e-9);
        assert_eq!(t.h_sync, 200.0);
        assert_eq!(t.v_sync, 5.0);
    }

    #[test]
    fn reduced_blanking_v1_1920x1080_60() {
        let t = compute(&CvtOptions {
            red_blank_ver: CvtReducedBlankingVersion::V1,
            h_pixels: 1920,
            v_lines: 1080,
            ip_freq_rqd: 60.0,
            ..Default::default()
        });
        assert!((t.act_pixel_freq - 138.5).abs() < 1e-9);
        assert_eq!(t.h_front_porch, 48.0);
        assert_eq!(t.h_sync, 32.0);
        assert_eq!(t.h_back_porch, 80.0);
    }
}
