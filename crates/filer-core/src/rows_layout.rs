use crate::Column;

#[derive(Clone, Copy, Debug)]
pub struct ColumnPrefs {
    pub kind: bool,
    pub size: bool,
    pub modified: bool,
    pub kind_width: f32,
    pub size_width: f32,
    pub modified_width: f32,
    pub order: [Column; 4],
}

impl Default for ColumnPrefs {
    fn default() -> Self {
        use Column::*;
        Self {
            kind: true,
            size: true,
            modified: true,
            kind_width: 112.0,
            size_width: 104.0,
            modified_width: 152.0,
            order: [Name, Kind, Size, Modified],
        }
    }
}

const ROW_CHECKBOX_WIDTH: f32 = 44.0;
const MIN_NAME_CELL_WIDTH: f32 = 144.0;
const COLUMN_DIVIDER_WIDTH: f32 = 1.0;
pub const ROW_PADDING_X: f32 = 8.0;

/// Rows header と body が共有する、view 幅から導く列 projection。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowColumns {
    pub checkbox_visible: bool,
    pub kind: bool,
    pub size: bool,
    pub modified: bool,
    pub name_width: f32,
    pub order: [Column; 4],
}

impl RowColumns {
    /// Width including the divider reserved before each metadata cell.
    pub fn width(self, column: Column, prefs: ColumnPrefs) -> f32 {
        match column {
            Column::Name => self.name_width,
            Column::Kind => prefs.kind_width + COLUMN_DIVIDER_WIDTH,
            Column::Size => prefs.size_width + COLUMN_DIVIDER_WIDTH,
            Column::Modified => prefs.modified_width + COLUMN_DIVIDER_WIDTH,
        }
    }

    pub fn visible_columns(self) -> impl Iterator<Item = Column> {
        self.order.into_iter().filter(move |column| match column {
            Column::Name => true,
            Column::Kind => self.kind,
            Column::Size => self.size,
            Column::Modified => self.modified,
        })
    }
}

pub fn project_columns(
    view_width: f32,
    enabled: ColumnPrefs,
    checkbox_visible: bool,
) -> RowColumns {
    let checkbox_width = if checkbox_visible {
        ROW_CHECKBOX_WIDTH
    } else {
        0.0
    };
    let content_width = (view_width - ROW_PADDING_X * 2.0 - checkbox_width).max(0.0);
    let mut columns = RowColumns {
        checkbox_visible,
        kind: enabled.kind,
        size: enabled.size,
        modified: enabled.modified,
        name_width: 0.0,
        order: enabled.order,
    };
    let kind_width = enabled.kind_width + COLUMN_DIVIDER_WIDTH;
    let modified_width = enabled.modified_width + COLUMN_DIVIDER_WIDTH;
    let size_width = enabled.size_width + COLUMN_DIVIDER_WIDTH;
    let mut metadata_width = 0.0;
    if columns.kind {
        metadata_width += kind_width;
    }
    if columns.modified {
        metadata_width += modified_width;
    }
    if columns.size {
        metadata_width += size_width;
    }
    // 狭いときに外す順は、更新日時、サイズ、種類。
    if columns.modified && content_width < MIN_NAME_CELL_WIDTH + metadata_width {
        columns.modified = false;
        metadata_width -= modified_width;
    }
    if columns.size && content_width < MIN_NAME_CELL_WIDTH + metadata_width {
        columns.size = false;
        metadata_width -= size_width;
    }
    if columns.kind && content_width < MIN_NAME_CELL_WIDTH + metadata_width {
        columns.kind = false;
        metadata_width -= kind_width;
    }
    columns.name_width = (content_width - metadata_width).max(MIN_NAME_CELL_WIDTH);
    columns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkbox_visibility_keeps_header_and_body_column_geometry_in_sync() {
        let prefs = ColumnPrefs {
            order: [Column::Kind, Column::Name, Column::Size, Column::Modified],
            ..ColumnPrefs::default()
        };
        let with_checkbox = project_columns(1000.0, prefs, true);
        let without_checkbox = project_columns(1000.0, prefs, false);

        assert_eq!(with_checkbox.order, without_checkbox.order);
        assert_eq!(with_checkbox.kind, without_checkbox.kind);
        assert_eq!(with_checkbox.size, without_checkbox.size);
        assert_eq!(with_checkbox.modified, without_checkbox.modified);
        assert!(with_checkbox.checkbox_visible);
        assert!(!without_checkbox.checkbox_visible);
        assert_eq!(
            without_checkbox.name_width - with_checkbox.name_width,
            ROW_CHECKBOX_WIDTH
        );

        // Header cells and body cells both consume RowColumns; confirm reordered fixed
        // columns keep the same divider coordinates on either side of the Name cell.
        let divider_positions = |columns: RowColumns| {
            let mut x = if columns.checkbox_visible {
                ROW_CHECKBOX_WIDTH
            } else {
                0.0
            };
            let mut positions = Vec::new();
            for column in columns.order {
                let (visible, width) = match column {
                    Column::Name => (true, columns.name_width),
                    Column::Kind => (columns.kind, prefs.kind_width),
                    Column::Size => (columns.size, prefs.size_width),
                    Column::Modified => (columns.modified, prefs.modified_width),
                };
                if visible {
                    x += width;
                    positions.push(x);
                    x += 1.0;
                }
            }
            positions
        };
        let header_with = divider_positions(with_checkbox);
        let body_with = divider_positions(with_checkbox);
        let header_without = divider_positions(without_checkbox);
        let body_without = divider_positions(without_checkbox);
        assert_eq!(header_with, body_with);
        assert_eq!(header_without, body_without);
        assert_eq!(header_with.len(), 4);
        assert_eq!(header_without.len(), 4);
    }

    #[test]
    fn columns_hide_metadata_in_priority_order_and_restore_at_thresholds() {
        let enabled = ColumnPrefs::default();
        let project = |width| project_columns(width, enabled, true);
        let name_threshold = ROW_PADDING_X * 2.0 + ROW_CHECKBOX_WIDTH + MIN_NAME_CELL_WIDTH;
        let kind_threshold = name_threshold + enabled.kind_width + COLUMN_DIVIDER_WIDTH;
        let size_threshold = kind_threshold + enabled.size_width + COLUMN_DIVIDER_WIDTH;
        let modified_threshold = size_threshold + enabled.modified_width + COLUMN_DIVIDER_WIDTH;

        let all = project(modified_threshold);
        assert!(all.kind && all.size && all.modified);
        assert_eq!(all.name_width, MIN_NAME_CELL_WIDTH);

        let modified_hidden = project(modified_threshold - 0.1);
        assert!(modified_hidden.kind && modified_hidden.size && !modified_hidden.modified);

        let size_hidden = project(size_threshold - 0.1);
        assert!(size_hidden.kind && !size_hidden.size && !size_hidden.modified);

        let name_only_columns = project(kind_threshold - 0.1);
        assert!(!name_only_columns.kind && !name_only_columns.size && !name_only_columns.modified);
        assert!(name_only_columns.name_width >= MIN_NAME_CELL_WIDTH);

        let narrow = project(180.0);
        assert!(!narrow.kind && !narrow.size && !narrow.modified);
        assert_eq!(narrow.name_width, MIN_NAME_CELL_WIDTH);

        let wide = project(2500.0);
        assert!(wide.kind && wide.size && wide.modified);
        assert!(wide.name_width > all.name_width);
    }
}
