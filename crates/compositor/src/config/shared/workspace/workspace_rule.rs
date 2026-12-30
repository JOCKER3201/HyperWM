// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::collections::BTreeMap;

use hyperwm_config::shared::complex::complex_data_types::CssGapData;

/// A workspace rule: the settings of one workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceRule {
    pub monitor: String,
    pub workspace_string: String,
    pub is_default: Option<bool>,
    pub is_persistent: Option<bool>,
    pub gaps_in: Option<CssGapData>,
    pub gaps_out: Option<CssGapData>,
    pub float_gaps: Option<CssGapData>,
    pub border_size: Option<i64>,
    pub decorate: Option<bool>,
    pub no_rounding: Option<bool>,
    pub no_border: Option<bool>,
    pub no_shadow: Option<bool>,
    pub on_created_empty_run_cmd: Option<String>,
    pub default_name: Option<String>,
    pub layout: Option<String>,
    pub layoutopts: BTreeMap<String, String>,
    pub animation_style: Option<String>,

    enabled: bool,
}

impl Default for WorkspaceRule {
    fn default() -> Self {
        Self {
            monitor: String::new(),
            workspace_string: String::new(),
            is_default: None,
            is_persistent: None,
            gaps_in: None,
            gaps_out: None,
            float_gaps: None,
            border_size: None,
            decorate: None,
            no_rounding: None,
            no_border: None,
            no_shadow: None,
            on_created_empty_run_cmd: None,
            default_name: None,
            layout: None,
            layoutopts: BTreeMap::new(),
            animation_style: None,
            enabled: true,
        }
    }
}

impl WorkspaceRule {
    /// merge other into us
    pub fn merge_left(&mut self, other: &WorkspaceRule) {
        if !other.monitor.is_empty() {
            self.monitor = other.monitor.clone();
        }
        if self.workspace_string.is_empty() {
            self.workspace_string = other.workspace_string.clone();
        }
        if other.is_default.is_some() {
            self.is_default = other.is_default;
        }
        if other.is_persistent.is_some() {
            self.is_persistent = other.is_persistent;
        }
        if other.gaps_in.is_some() {
            self.gaps_in = other.gaps_in;
        }
        if other.gaps_out.is_some() {
            self.gaps_out = other.gaps_out;
        }
        if other.float_gaps.is_some() {
            self.float_gaps = other.float_gaps;
        }
        if other.border_size.is_some() {
            self.border_size = other.border_size;
        }
        if other.no_border.is_some() {
            self.no_border = other.no_border;
        }
        if other.no_rounding.is_some() {
            self.no_rounding = other.no_rounding;
        }
        if other.decorate.is_some() {
            self.decorate = other.decorate;
        }
        if other.no_shadow.is_some() {
            self.no_shadow = other.no_shadow;
        }
        if other.on_created_empty_run_cmd.is_some() {
            self.on_created_empty_run_cmd = other.on_created_empty_run_cmd.clone();
        }
        if other.default_name.is_some() {
            self.default_name = other.default_name.clone();
        }
        if other.layout.is_some() {
            self.layout = other.layout.clone();
        }
        if !other.layoutopts.is_empty() {
            for (k, v) in &other.layoutopts {
                self.layoutopts.insert(k.clone(), v.clone());
            }
        }
        if other.animation_style.is_some() {
            self.animation_style = other.animation_style.clone();
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_left_takes_what_other_sets() {
        let mut a = WorkspaceRule {
            workspace_string: "1".into(),
            monitor: "DP-1".into(),
            border_size: Some(2),
            ..Default::default()
        };
        a.layoutopts.insert("a".into(), "1".into());
        let mut b = WorkspaceRule {
            workspace_string: "2".into(),
            gaps_in: Some(CssGapData::from_global(3)),
            ..Default::default()
        };
        b.layoutopts.insert("b".into(), "2".into());
        a.merge_left(&b);
        assert_eq!(a.workspace_string, "1");
        assert_eq!(a.monitor, "DP-1");
        assert_eq!(a.border_size, Some(2));
        assert_eq!(a.gaps_in, Some(CssGapData::from_global(3)));
        assert_eq!(a.layoutopts.len(), 2);
        assert!(a.is_enabled());
        a.set_enabled(false);
        assert!(!a.is_enabled());
    }
}
