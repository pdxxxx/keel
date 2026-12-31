// Fixed budgets for the single Compact policy. Proof and diagnostic lines are exempt.
#[derive(Clone, Debug)]
pub struct CompactConfig {
    pub max_rg_per_file: usize,
    pub max_rg_total: usize,
    pub max_diff_lines: usize,
    pub max_diff_context: usize,
    pub max_log_entries: usize,
    pub max_fs_entries: usize,
    pub max_generic_lines: usize,
    pub max_line_chars: usize,
}

impl Default for CompactConfig {
    fn default() -> Self {
        Self {
            max_rg_per_file: 6,
            max_rg_total: 30,
            max_diff_lines: 80,
            max_diff_context: 1,
            max_log_entries: 25,
            max_fs_entries: 32,
            max_generic_lines: 32,
            max_line_chars: 160,
        }
    }
}
