// Ported from libdisplay-info 0.3.0 (MIT):
//   gtf.c
//   include/libdisplay-info/gtf.h
// See LICENSES/libdisplay-info-MIT.txt.
//
// VESA Generalized Timing Formula.

/// The input parameter `IP_PARAM` selects (`enum di_gtf_ip_param`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GtfIpParam {
    #[default]
    VFrameRate,
    HFreq,
    HPixels,
}

/// Options for [`compute`] (`struct di_gtf_options`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GtfOptions {
    pub h_pixels: i32,
    pub v_lines: i32,
    pub margins_rqd: bool,
    pub ip_param: GtfIpParam,
    pub ip_freq_rqd: f64,
    pub int_rqd: bool,
    pub m: f64,
    pub c: f64,
    pub k: f64,
    pub j: f64,
}

pub const GTF_DEFAULT_M: f64 = 600.0;
pub const GTF_DEFAULT_C: f64 = 40.0;
pub const GTF_DEFAULT_K: f64 = 128.0;
pub const GTF_DEFAULT_J: f64 = 20.0;

/// The computed timing (`struct di_gtf_timing`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GtfTiming {
    pub h_pixels: i32,
    pub v_lines: i32,
    pub h_sync: i32,
    pub v_sync: i32,
    pub h_front_porch: i32,
    pub h_back_porch: i32,
    pub v_front_porch: i32,
    pub v_back_porch: i32,
    pub h_border: i32,
    pub v_border: i32,
    /// In MHz.
    pub pixel_freq_mhz: f64,
}

const CELL_GRAN: f64 = 8.0;
const MARGIN_PERC: f64 = 1.8;
const MIN_PORCH: f64 = 1.0;
const V_SYNC_RQD: f64 = 3.0;
const H_SYNC_PERC: f64 = 8.0;
const MIN_VSYNC_BP: f64 = 550.0;

/// `di_gtf_compute()`.
pub fn compute(options: &GtfOptions) -> GtfTiming {
    let c_prime = ((options.c - options.j) * options.k / 256.0) + options.j;
    let m_prime = options.k / 256.0 * options.m;

    let h_pixels_rnd = (f64::from(options.h_pixels) / CELL_GRAN).round() * CELL_GRAN;
    let v_lines_rnd = if options.int_rqd {
        (f64::from(options.v_lines) / 2.0).round()
    } else {
        f64::from(options.v_lines)
    };
    let h_margin = if options.margins_rqd {
        (h_pixels_rnd * MARGIN_PERC / 100.0 / CELL_GRAN).round() * CELL_GRAN
    } else {
        0.0
    };
    let v_margin = if options.margins_rqd {
        (MARGIN_PERC / 100.0 * v_lines_rnd).round()
    } else {
        0.0
    };
    let interlace = if options.int_rqd { 0.5 } else { 0.0 };
    let total_active_pixels = h_pixels_rnd + h_margin * 2.0;

    let (v_sync_bp, h_blank_pixels, total_pixels, pixel_freq) = match options.ip_param {
        GtfIpParam::VFrameRate => {
            // vertical frame frequency (Hz)
            let v_field_rate_rqd = if options.int_rqd {
                options.ip_freq_rqd * 2.0
            } else {
                options.ip_freq_rqd
            };
            let h_period_est = (1.0 / v_field_rate_rqd - MIN_VSYNC_BP / 1_000_000.0)
                / (v_lines_rnd + v_margin * 2.0 + MIN_PORCH + interlace)
                * 1_000_000.0;
            let v_sync_bp = (MIN_VSYNC_BP / h_period_est).round();
            let total_v_lines = v_lines_rnd + v_margin * 2.0 + v_sync_bp + interlace + MIN_PORCH;
            let v_field_rate_est = 1.0 / h_period_est / total_v_lines * 1_000_000.0;
            let h_period = h_period_est / (v_field_rate_rqd / v_field_rate_est);
            let ideal_duty_cycle = c_prime - m_prime * h_period / 1000.0;
            let h_blank_pixels = (total_active_pixels * ideal_duty_cycle
                / (100.0 - ideal_duty_cycle)
                / (2.0 * CELL_GRAN))
                .round()
                * 2.0
                * CELL_GRAN;
            let total_pixels = total_active_pixels + h_blank_pixels;
            let pixel_freq = total_pixels / h_period;
            (v_sync_bp, h_blank_pixels, total_pixels, pixel_freq)
        }
        GtfIpParam::HFreq => {
            // horizontal frequency (kHz)
            let h_freq = options.ip_freq_rqd;
            let v_sync_bp = (MIN_VSYNC_BP * h_freq / 1000.0).round();
            let ideal_duty_cycle = c_prime - m_prime / h_freq;
            let h_blank_pixels = (total_active_pixels * ideal_duty_cycle
                / (100.0 - ideal_duty_cycle)
                / (2.0 * CELL_GRAN))
                .round()
                * 2.0
                * CELL_GRAN;
            let total_pixels = total_active_pixels + h_blank_pixels;
            let pixel_freq = total_pixels * h_freq / 1000.0;
            (v_sync_bp, h_blank_pixels, total_pixels, pixel_freq)
        }
        GtfIpParam::HPixels => {
            // pixel clock rate (MHz)
            let pixel_freq = options.ip_freq_rqd;
            let ideal_h_period = (c_prime - 100.0
                + ((100.0 - c_prime) * (100.0 - c_prime)
                    + 0.4 * m_prime * (total_active_pixels + h_margin * 2.0) / pixel_freq)
                    .sqrt())
                / 2.0
                / m_prime
                * 1000.0;
            let ideal_duty_cycle = c_prime - m_prime * ideal_h_period / 1000.0;
            let h_blank_pixels = (total_active_pixels * ideal_duty_cycle
                / (100.0 - ideal_duty_cycle)
                / (2.0 * CELL_GRAN))
                .round()
                * 2.0
                * CELL_GRAN;
            let total_pixels = total_active_pixels + h_blank_pixels;
            let h_freq = pixel_freq / total_pixels * 1000.0;
            let v_sync_bp = (MIN_VSYNC_BP * h_freq / 1000.0).round();
            (v_sync_bp, h_blank_pixels, total_pixels, pixel_freq)
        }
    };

    let v_back_porch = v_sync_bp - V_SYNC_RQD;
    let h_sync = (H_SYNC_PERC / 100.0 * total_pixels / CELL_GRAN).round() * CELL_GRAN;
    let h_front_porch = h_blank_pixels / 2.0 - h_sync;

    GtfTiming {
        h_pixels: h_pixels_rnd as i32,
        v_lines: options.v_lines,
        v_sync: V_SYNC_RQD as i32,
        h_sync: h_sync as i32,
        v_front_porch: MIN_PORCH as i32,
        v_back_porch: v_back_porch as i32,
        h_front_porch: h_front_porch as i32,
        h_back_porch: (h_front_porch + h_sync) as i32,
        h_border: h_margin as i32,
        v_border: v_margin as i32,
        pixel_freq_mhz: pixel_freq,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_gtf_1920x1080_60() {
        let t = compute(&GtfOptions {
            h_pixels: 1920,
            v_lines: 1080,
            ip_param: GtfIpParam::VFrameRate,
            ip_freq_rqd: 60.0,
            m: GTF_DEFAULT_M,
            c: GTF_DEFAULT_C,
            k: GTF_DEFAULT_K,
            j: GTF_DEFAULT_J,
            ..Default::default()
        });
        // Modeline 172.80 1920 2040 2248 2576 1080 1081 1084 1118
        assert!((t.pixel_freq_mhz - 172.8).abs() < 0.05);
        assert_eq!(t.h_front_porch, 120);
        assert_eq!(t.h_sync, 208);
        assert_eq!(t.h_back_porch, 328);
        assert_eq!(t.v_front_porch, 1);
        assert_eq!(t.v_sync, 3);
        assert_eq!(t.v_back_porch, 34);
    }
}
