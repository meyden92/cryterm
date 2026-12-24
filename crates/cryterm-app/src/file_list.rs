//! What a File Pane lists, as rows of a table.

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use cryterm_files::{Entry, EntryKind, FilePath};
use cryterm_ui::{TruncatedText, tokens};
use gpui_kit::{
    App, Context, FontWeight, IntoElement, Pixels, Role, SharedString, Stateful, TestSupportExt,
    WeakEntity, Window,
    assets::IconName,
    component::{
        Icon, SelectionKey,
        menu::PopupMenu,
        table::{Column, TableDelegate, TableState},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    file_drag::{draggable, drop_target},
    file_pane::{FilePane, Half, Named, Naming},
    file_texts::{mode_text, modified_text, size_text},
};

/// The order of the columns.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Detail {
    Name,
    Size,
    Modified,
    Permissions,
    Owner,
    Group,
}

const DETAILS: [Detail; 6] = [
    Detail::Name,
    Detail::Size,
    Detail::Modified,
    Detail::Permissions,
    Detail::Owner,
    Detail::Group,
];

/// Those that are in view whatever the width. The user scrolls to the others.
const ALWAYS_IN_VIEW: usize = 3;

const NAME_MIN_WIDTH: Pixels = px(120.);
/// With less room for the names, the last columns go out of view.
const NAME_GOOD_WIDTH: Pixels = px(200.);
/// What the table draws behind the last column, out of view if not all of them fit.
const END_WIDTH: Pixels = px(12.);

impl Detail {
    fn title(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Modified => "Modified (UTC)",
            Self::Permissions => "Permissions",
            Self::Owner => "Owner",
            Self::Group => "Group",
        }
    }

    /// `None` for the name, which gets what is left.
    fn width(self) -> Option<Pixels> {
        match self {
            Self::Name => None,
            Self::Size => Some(px(68.)),
            Self::Modified => Some(px(124.)),
            Self::Permissions => Some(px(92.)),
            Self::Owner | Self::Group => Some(px(84.)),
        }
    }

    fn sort(self) -> Option<SortBy> {
        match self {
            Self::Name => Some(SortBy::Name),
            Self::Size => Some(SortBy::Size),
            Self::Modified => Some(SortBy::Modified),
            Self::Permissions | Self::Owner | Self::Group => None,
        }
    }

    fn text(self, entry: &Entry) -> String {
        match self {
            Self::Name => entry.name.clone(),
            Self::Size if is_folder(entry) => String::new(),
            Self::Size => size_text(entry.size),
            Self::Modified => modified_text(entry.modified),
            Self::Permissions => mode_text(entry),
            Self::Owner => entry.owner.clone().unwrap_or_default(),
            Self::Group => entry.group.clone().unwrap_or_default(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Size,
    Modified,
}

/// Folders come first in every order.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sort {
    by: SortBy,
    is_descending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            by: SortBy::Name,
            is_descending: false,
        }
    }
}

/// Leads to a folder, itself or as a link.
pub(crate) fn is_folder(entry: &Entry) -> bool {
    entry.kind == EntryKind::Folder || entry.leads_to_folder
}

struct Item {
    entry: Entry,
    /// The name in lower case.
    key: String,
    /// Stays the same as long as the user looks at this folder.
    id: u64,
}

impl Item {
    fn compare(&self, other: &Self, sort: Sort) -> Ordering {
        let (a, b) = (&self.entry, &other.entry);
        let by_name = || {
            natural(&self.key, &other.key)
                .then_with(|| a.name.cmp(&b.name))
                .then(self.id.cmp(&other.id))
        };
        let order = match sort.by {
            SortBy::Name => by_name(),
            // The size of a folder says nothing.
            SortBy::Size if is_folder(a) => Ordering::Equal,
            SortBy::Size => a.size.cmp(&b.size),
            SortBy::Modified => a.modified.cmp(&b.modified),
        };
        let order = match sort.is_descending {
            true => order.reverse(),
            false => order,
        };
        is_folder(b)
            .cmp(&is_folder(a))
            .then(order)
            .then_with(by_name)
    }
}

/// Compares numbers by their value, so that `log2` comes before `log10`.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let (a_number, a_rest) = split_number(a);
        let (b_number, b_rest) = split_number(b);
        if !a_number.is_empty() && !b_number.is_empty() {
            let [a_value, b_value] = [a_number, b_number].map(|it| it.trim_start_matches('0'));
            let order = a_value.len().cmp(&b_value.len());
            let order = order.then_with(|| a_value.cmp(b_value));
            if order.is_ne() {
                return order;
            }
            (a, b) = (a_rest, b_rest);
            continue;
        }
        let (mut a_chars, mut b_chars) = (a.chars(), b.chars());
        match (a_chars.next(), b_chars.next()) {
            (Some(x), Some(y)) if x == y => (a, b) = (a_chars.as_str(), b_chars.as_str()),
            (x, y) => return x.cmp(&y),
        }
    }
}

/// The digits at the beginning, and what comes after them.
fn split_number(text: &str) -> (&str, &str) {
    let end = text.find(|character: char| !character.is_ascii_digit());
    text.split_at(end.unwrap_or(text.len()))
}

/// The numbers of what is in a folder. A file that vanishes and comes again gets another
/// one.
#[derive(Clone, Default)]
pub(crate) struct Ids {
    known: Arc<HashMap<FilePath, u64>>,
    next: u64,
}

/// What is in a folder, in the order in which it is shown.
pub(crate) struct Contents {
    items: Vec<Item>,
    ids: Ids,
    sort: Sort,
}

impl Contents {
    /// Takes a while for many entries, so it should not keep the window waiting.
    pub fn new(entries: Vec<Entry>, Ids { known, mut next }: Ids, sort: Sort) -> Self {
        let mut ids = HashMap::with_capacity(entries.len());
        let items = entries.into_iter().map(|entry| {
            let id = known.get(&entry.path).copied().unwrap_or_else(|| {
                next += 1;
                next
            });
            ids.insert(entry.path.clone(), id);
            Item {
                key: entry.name.to_lowercase(),
                id,
                entry,
            }
        });
        let mut items: Vec<_> = items.collect();
        items.sort_by(|a, b| a.compare(b, sort));
        Self {
            items,
            ids: Ids {
                known: Arc::new(ids),
                next,
            },
            sort,
        }
    }
}

pub(crate) struct FileList {
    half: Half,
    pane: WeakEntity<FilePane>,
    items: Vec<Item>,
    ids: Ids,
    /// The positions of the items that are shown.
    rows: Vec<usize>,
    pub sort: Sort,
    shows_hidden: bool,
    /// The user is typing a name. Something new has a row of its own above all others.
    pub naming: Option<Naming>,
    /// Those to which something is happening.
    pub muted: HashSet<FilePath>,
    /// Of the whole table.
    width: Pixels,
}

impl FileList {
    pub fn new(half: Half, pane: WeakEntity<FilePane>, shows_hidden: bool) -> Self {
        Self {
            half,
            pane,
            items: Vec::new(),
            ids: Ids::default(),
            rows: Vec::new(),
            sort: Sort::default(),
            shows_hidden,
            naming: None,
            muted: HashSet::new(),
            width: px(0.),
        }
    }

    pub fn set_contents(&mut self, contents: Contents) {
        self.items = contents.items;
        self.ids = contents.ids;
        // The user may have chosen another order meanwhile.
        if contents.sort != self.sort {
            self.items.sort_by(|a, b| a.compare(b, self.sort));
        }
        self.find_rows();
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.rows.clear();
        self.naming = None;
    }

    /// For the same folder, so that the selection stays.
    pub fn ids(&self) -> Ids {
        self.ids.clone()
    }

    pub fn show_hidden(&mut self, shows_hidden: bool) {
        self.shows_hidden = shows_hidden;
        self.find_rows();
    }

    fn find_rows(&mut self) {
        let items = self.items.iter().enumerate();
        let shown = items.filter(|(_, item)| self.shows_hidden || !item.entry.is_hidden);
        self.rows = shown.map(|(index, _)| index).collect();
    }

    pub fn entry(&self, row: usize) -> Option<&Entry> {
        Some(&self.item(row)?.entry)
    }

    /// `None` for something new.
    fn item(&self, row: usize) -> Option<&Item> {
        let row = row.checked_sub(self.new_rows())?;
        self.items.get(*self.rows.get(row)?)
    }

    /// How many rows stand above those of the files.
    fn new_rows(&self) -> usize {
        let naming = self.naming.as_ref();
        usize::from(naming.is_some_and(|naming| !matches!(naming.named, Named::Existing(_))))
    }

    /// The row with the field for a name.
    pub fn naming_row(&self) -> Option<usize> {
        match &self.naming.as_ref()?.named {
            Named::NewFolder | Named::NewFile => Some(0),
            Named::Existing(path) => self.row_of(path),
        }
    }

    fn row_count(&self) -> usize {
        self.new_rows() + self.rows.len()
    }

    pub fn row_of(&self, path: &FilePath) -> Option<usize> {
        let mut rows = 0..self.row_count();
        rows.find(|row| self.item(*row).is_some_and(|item| item.entry.path == *path))
    }

    /// The next row from `start` on whose name begins like this, in any case. After the
    /// last one, it goes on with the first.
    pub fn row_with(&self, beginning: &str, start: usize) -> Option<usize> {
        let count = self.row_count();
        let beginning = beginning.to_lowercase();
        let mut rows = (0..count).map(|row| (start + row) % count);
        rows.find(|row| {
            let item = self.item(*row);
            item.is_some_and(|item| item.key.starts_with(&beginning))
        })
    }

    /// Returns whether the columns change with it.
    pub fn set_width(&mut self, width: Pixels) -> bool {
        let is_new = self.width != width;
        self.width = width;
        is_new
    }

    fn name_width(&self) -> Pixels {
        let others = |details: &[Detail]| {
            let widths = details.iter().filter_map(|detail| detail.width());
            widths.fold(Pixels::ZERO, |sum, width| sum + width)
        };
        let beside_all = self.width - others(&DETAILS) - END_WIDTH;
        match beside_all >= NAME_GOOD_WIDTH {
            true => beside_all,
            false => (self.width - others(&DETAILS[..ALWAYS_IN_VIEW])).max(NAME_MIN_WIDTH),
        }
    }

    fn sort_by(&mut self, by: SortBy) {
        self.sort = Sort {
            is_descending: self.sort.by == by && !self.sort.is_descending,
            by,
        };
        self.items.sort_by(|a, b| a.compare(b, self.sort));
        self.find_rows();
    }

    /// The head of a column that the user can sort by.
    fn sort_button(
        &self,
        detail: Detail,
        by: SortBy,
        cx: &Context<TableState<Self>>,
    ) -> impl IntoElement + use<> {
        let is_sorted = self.sort.by == by;
        let order = match (is_sorted, self.sort.is_descending) {
            (false, _) => "",
            (true, false) => ", ascending",
            (true, true) => ", descending",
        };
        let icon = match self.sort.is_descending {
            true => IconName::ChevronDown,
            false => IconName::ChevronUp,
        };
        head(detail)
            .id(("sort", detail as usize))
            .role(Role::Button)
            .aria_label(format!("Sort by {}{order}", detail.title()))
            .tab_index(0)
            .cursor_pointer()
            .hover(|head| head.text_color(tokens::TEXT))
            .focus_visible(|head| head.text_color(tokens::TEXT))
            .on_click(cx.listener(move |table, _, _, cx| {
                table.delegate_mut().sort_by(by);
                table.refresh(cx);
            }))
            .when(is_sorted, |head| {
                head.child(Icon::new(icon).size(tokens::FONT_SIZE_S))
            })
            .test_support()
    }
}

fn head(detail: Detail) -> gpui_kit::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(tokens::SPACE_XS)
        .text_size(tokens::FONT_SIZE_S)
        .font_weight(FontWeight::MEDIUM)
        .text_color(tokens::TEXT_MUTED)
        .child(div().min_w_0().truncate().child(detail.title()))
}

fn icon(entry: &Entry) -> IconName {
    match (entry.kind, entry.leads_to_folder) {
        (EntryKind::Folder, _) => IconName::Folder,
        (EntryKind::Link, true) => IconName::FolderSymlink,
        (EntryKind::Link, false) => IconName::FileSymlink,
        (EntryKind::File | EntryKind::Other, _) => IconName::File,
    }
}

/// What it is, for whoever does not see the icon.
fn kind(entry: &Entry) -> &'static str {
    match (entry.kind, entry.leads_to_folder) {
        (EntryKind::Folder, _) => "folder",
        (EntryKind::Link, true) => "link to a folder",
        (EntryKind::Link, false) => "link",
        (EntryKind::File | EntryKind::Other, _) => "file",
    }
}

impl TableDelegate for FileList {
    fn columns_count(&self, _: &App) -> usize {
        DETAILS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.row_count()
    }

    fn column(&self, index: usize, _: &App) -> Column {
        let detail = DETAILS[index];
        let title = detail.title();
        let width = detail.width().unwrap_or_else(|| self.name_width());
        let column = Column::new(title, title);
        // The narrowest one first, because the width is checked against it.
        column.min_width(px(0.)).width(width).resizable(false)
    }

    fn render_th(
        &mut self,
        index: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let detail = DETAILS[index];
        match detail.sort() {
            Some(by) => self.sort_button(detail, by, cx).into_any_element(),
            None => head(detail).into_any_element(),
        }
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<gpui_kit::Div> {
        let line = div().id(("file", row));
        let entry = self.entry(row).filter(|_| self.naming_row() != Some(row));
        let Some(entry) = entry else {
            return line;
        };
        let is_muted = self.muted.contains(&entry.path);
        let line = line.when(is_muted, |line| line.opacity(0.5));
        let line = draggable(line, entry, self.half, self.pane.clone());
        if !is_folder(entry) {
            return line;
        }
        let folder = entry.path.clone();
        // So that the whole list is no target at the same time.
        let line = line.when(cx.has_active_drag(), |line| {
            line.block_mouse_except_scroll()
        });
        drop_target(line, &self.pane, move |_| Some(folder.clone()))
    }

    fn context_menu(
        &mut self,
        row: usize,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        match (self.entry(row), self.pane.upgrade()) {
            (Some(entry), Some(pane)) => {
                pane.update(cx, |_, cx| FilePane::context_menu(entry, menu, cx))
            }
            _ => menu,
        }
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let detail = DETAILS[column];
        let cell = div().w_full().min_w_0().text_size(tokens::FONT_SIZE_M);
        let named = self.naming.as_ref();
        let named = named.filter(|_| detail == Detail::Name && self.naming_row() == Some(row));
        let entry = self.entry(row);
        let icon = match (entry, named.map(|naming| &naming.named)) {
            (Some(entry), _) => icon(entry),
            (None, Some(Named::NewFolder)) => IconName::Folder,
            (None, _) => IconName::File,
        };
        let with_icon = |cell: gpui_kit::Div| {
            cell.flex().items_center().gap(tokens::SPACE_S).child(
                Icon::new(icon)
                    .flex_shrink_0()
                    .size(tokens::FONT_SIZE_L)
                    .text_color(tokens::TEXT_MUTED),
            )
        };
        if let Some(naming) = named {
            return with_icon(cell).child(naming.row(&self.pane));
        }
        let Some(entry) = entry else {
            return cell;
        };
        let text = detail.text(entry);
        match detail {
            Detail::Name => with_icon(cell).child(TruncatedText::new("name", text)),
            _ => cell
                .text_size(tokens::FONT_SIZE_S)
                .text_color(tokens::TEXT_MUTED)
                .truncate()
                .child(text),
        }
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        Some(DETAILS[column].text(self.entry(row)?).into())
    }

    fn row_label(&self, row: usize, _: &App) -> Option<SharedString> {
        let Some(entry) = self.entry(row) else {
            return Some(self.naming.as_ref()?.label().into());
        };
        let details = [Detail::Size, Detail::Modified].map(|detail| detail.text(entry));
        let details = details.into_iter().filter(|text| !text.is_empty());
        let parts = [entry.name.clone(), kind(entry).to_owned()];
        let parts: Vec<_> = parts.into_iter().chain(details).collect();
        Some(parts.join(", ").into())
    }

    fn row_key(&self, row: usize, _: &App) -> Option<SelectionKey> {
        Some(self.item(row)?.id.into())
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let pane = self.pane.upgrade();
        div().size_full().children(pane.map(|pane| {
            let hidden = self.items.len();
            pane.update(cx, |pane, cx| pane.emptiness(hidden, cx))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_numbers_in_names_by_their_value() {
        let mut names = [
            "log10", "log2", "log", "log02b", "a100", "a99x", "log2a", "b",
        ];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            [
                "a99x", "a100", "b", "log", "log2", "log2a", "log02b", "log10"
            ]
        );
    }
}
