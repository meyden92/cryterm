//! Draws box and block characters from the geometry of a cell, so that
//! neighbors join without gaps in any font.
//!
//! The geometry of the block elements is adapted from Zed:
//! <https://github.com/zed-industries/zed/blob/f8d55a03a6e2e625a8e26b69aee45035e07a6e0f/crates/terminal_view/src/terminal_element.rs>
//! Copyright Zed Industries, Inc., licensed under GPL-3.0-or-later.

/// The shape of a character in a cell. All lengths are pixels of the screen,
/// from the top left corner of the cell.
#[derive(Debug, PartialEq)]
pub(crate) struct Shape {
    pub(crate) rectangles: Vec<Rectangle>,
    pub(crate) curves: Vec<Curve>,
    /// How thick `curves` are.
    pub(crate) thickness: i32,
    pub(crate) opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rectangle {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) right: i32,
    pub(crate) bottom: i32,
}

/// A curve between two points, bent towards a third.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Curve {
    pub(crate) from: (f32, f32),
    pub(crate) towards: (f32, f32),
    pub(crate) to: (f32, f32),
}

/// The shape of `character` in a cell of the given size, or `None` when the
/// font draws it.
pub(crate) fn shape(character: char, width: i32, height: i32) -> Option<Shape> {
    let mut shape = Shape {
        rectangles: Vec::new(),
        curves: Vec::new(),
        thickness: Weight::Light.thickness(width),
        opacity: 1.,
    };
    match character {
        '┄' | '┅' | '┆' | '┇' | '┈' | '┉' | '┊' | '┋' | '╌' | '╍' | '╎' | '╏' =>
        {
            shape.rectangles = dashes(character, width, height);
        }
        '╭' | '╮' | '╯' | '╰' => shape.round_corner(character, width, height),
        '╱' | '╲' | '╳' => {
            let (width, height) = (width as f32, height as f32);
            if character != '╲' {
                shape.line((0., height), (width, 0.));
            }
            if character != '╱' {
                shape.line((0., 0.), (width, height));
            }
        }
        '\u{2500}'..='\u{257f}' => {
            let arms = LINES[character as usize - 0x2500].as_bytes();
            let arms = std::array::from_fn(|index| Weight::from_digit(arms[index]));
            shape.rectangles = lines(arms, width, height);
        }
        '\u{2580}'..='\u{259f}' => {
            let (eighths, opacity) = block(character);
            shape.opacity = opacity;
            shape.rectangles = eighths
                .into_iter()
                .map(|[left, top, right, bottom]| Rectangle {
                    left: eighth(left, width),
                    top: eighth(top, height),
                    right: eighth(right, width),
                    bottom: eighth(bottom, height),
                })
                .collect();
        }
        _ => return None,
    }
    Some(shape)
}

fn eighth(count: i32, length: i32) -> i32 {
    (count * length + 4) / 8
}

/// The filled parts of a block element as left, top, right and bottom edges in
/// eighths of the cell, and their opacity.
fn block(character: char) -> (Vec<[i32; 4]>, f32) {
    const UPPER_LEFT: [i32; 4] = [0, 0, 4, 4];
    const UPPER_RIGHT: [i32; 4] = [4, 0, 8, 4];
    const LOWER_LEFT: [i32; 4] = [0, 4, 4, 8];
    const LOWER_RIGHT: [i32; 4] = [4, 4, 8, 8];
    const FULL: [i32; 4] = [0, 0, 8, 8];

    let code = character as i32;
    let opacity = match character {
        '░' => 0.25,
        '▒' => 0.5,
        '▓' => 0.75,
        _ => 1.,
    };
    let parts = match character {
        '▀' => vec![[0, 0, 8, 4]],
        // Lower blocks, one eighth higher each.
        '▁'..='█' => vec![[0, 8 - (code - 0x2580), 8, 8]],
        // Left blocks, one eighth narrower each.
        '▉'..='▏' => vec![[0, 0, 0x2590 - code, 8]],
        '▐' => vec![[4, 0, 8, 8]],
        '▔' => vec![[0, 0, 8, 1]],
        '▕' => vec![[7, 0, 8, 8]],
        '▖' => vec![LOWER_LEFT],
        '▗' => vec![LOWER_RIGHT],
        '▘' => vec![UPPER_LEFT],
        '▙' => vec![UPPER_LEFT, LOWER_LEFT, LOWER_RIGHT],
        '▚' => vec![UPPER_LEFT, LOWER_RIGHT],
        '▛' => vec![UPPER_LEFT, UPPER_RIGHT, LOWER_LEFT],
        '▜' => vec![UPPER_LEFT, UPPER_RIGHT, LOWER_RIGHT],
        '▝' => vec![UPPER_RIGHT],
        '▞' => vec![UPPER_RIGHT, LOWER_LEFT],
        '▟' => vec![UPPER_RIGHT, LOWER_LEFT, LOWER_RIGHT],
        _ => vec![FULL],
    };
    (parts, opacity)
}

impl Shape {
    fn line(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.curves.push(Curve {
            from,
            towards: from,
            to,
        });
    }

    fn round_corner(&mut self, character: char, width: i32, height: i32) {
        // The middle of the light lines that continue in the next cells.
        let middle = |length: i32| {
            let (start, end) = Weight::Light.strokes(length, width)[0];
            (start + end) as f32 / 2.
        };
        let (x, y) = (middle(width), middle(height));
        let radius = x.min(y);
        let right = matches!(character, '╭' | '╰');
        let down = matches!(character, '╭' | '╮');
        let (side, toward_side) = if right { (width as f32, 1.) } else { (0., -1.) };
        let (end, toward_end) = if down { (height as f32, 1.) } else { (0., -1.) };
        let on_row = (x + toward_side * radius, y);
        let on_column = (x, y + toward_end * radius);
        self.line((side, y), on_row);
        self.curves.push(Curve {
            from: on_row,
            towards: (x, y),
            to: on_column,
        });
        self.line(on_column, (x, end));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Weight {
    Light,
    Heavy,
    Double,
}

impl Weight {
    fn from_digit(digit: u8) -> Option<Self> {
        match digit {
            b'1' => Some(Self::Light),
            b'2' => Some(Self::Heavy),
            b'3' => Some(Self::Double),
            _ => None,
        }
    }

    /// The thickness of each stroke, for a cell of the given width.
    fn thickness(self, cell_width: i32) -> i32 {
        let light = ((cell_width + 4) / 8).max(1);
        if self == Self::Heavy {
            2 * light
        } else {
            light
        }
    }

    /// Where the strokes of a centered line start and end across `length`.
    fn strokes(self, length: i32, cell_width: i32) -> Vec<(i32, i32)> {
        let thickness = self.thickness(cell_width);
        if self == Self::Double {
            let start = (length - 3 * thickness) / 2;
            vec![
                (start, start + thickness),
                (start + 2 * thickness, start + 3 * thickness),
            ]
        } else {
            let start = (length - thickness) / 2;
            vec![(start, start + thickness)]
        }
    }
}

fn dashes(character: char, width: i32, height: i32) -> Vec<Rectangle> {
    let count = match character {
        '┄' | '┅' | '┆' | '┇' => 3,
        '┈' | '┉' | '┊' | '┋' => 4,
        _ => 2,
    };
    let weight = match character {
        '┅' | '┇' | '┉' | '┋' | '╍' | '╏' => Weight::Heavy,
        _ => Weight::Light,
    };
    let horizontal = matches!(character, '┄' | '┅' | '┈' | '┉' | '╌' | '╍');
    let (along, across) = if horizontal {
        (width, height)
    } else {
        (height, width)
    };
    let stroke = weight.strokes(across, width)[0];
    (0..count)
        .map(|index| {
            let (start, end) = (index * along / count, (index + 1) * along / count);
            let gap = ((end - start) / 3).max(1);
            rectangle(horizontal, (start, end - gap), stroke)
        })
        .collect()
}

fn rectangle(horizontal: bool, along: (i32, i32), across: (i32, i32)) -> Rectangle {
    let (x, y) = if horizontal {
        (along, across)
    } else {
        (across, along)
    };
    Rectangle {
        left: x.0,
        top: y.0,
        right: x.1,
        bottom: y.1,
    }
}

/// Lines from the center of the cell to its upper, right, lower and left edge.
fn lines(arms: [Option<Weight>; 4], width: i32, height: i32) -> Vec<Rectangle> {
    let [up, right, down, left] = arms;
    let mut rectangles = Vec::new();
    for (index, weight) in arms.into_iter().enumerate() {
        let Some(weight) = weight else { continue };
        let horizontal = index % 2 == 1;
        // Whether the arm points right or down.
        let forward = index == 1 || index == 2;
        let (along, across) = if horizontal {
            (width, height)
        } else {
            (height, width)
        };
        let sides = if horizontal {
            [up, down]
        } else {
            [left, right]
        };
        let opposite = arms[(index + 2) % 4];

        // How far the arm reaches into the center to meet a crossing line: to
        // the first of its strokes, or past it to the last.
        let edge = |crossing: Weight, last: bool| {
            let strokes = crossing.strokes(along, width);
            if forward == last {
                let (start, end) = strokes[0];
                if forward { start } else { end }
            } else {
                let (start, end) = strokes[strokes.len() - 1];
                if forward { start } else { end }
            }
        };
        let center = along / 2;

        let strokes = weight.strokes(across, width);
        for (side, stroke) in strokes.iter().enumerate() {
            let inner = if weight == Weight::Double {
                // Each stroke turns into the line on its side, or goes around
                // the outside of the line on the other.
                match (sides[side], sides[1 - side]) {
                    (Some(near), _) => edge(near, false),
                    (None, Some(far)) => edge(far, true),
                    (None, None) => center,
                }
            } else {
                match sides {
                    [None, None] => center,
                    // It runs through a double line unless it ends there.
                    [Some(Weight::Double), Some(Weight::Double)] if opposite.is_none() => {
                        edge(Weight::Double, false)
                    }
                    [Some(Weight::Double), Some(Weight::Double)] => center,
                    [Some(crossing), None] | [None, Some(crossing)] => edge(crossing, true),
                    [Some(Weight::Heavy), Some(_)] | [Some(_), Some(Weight::Heavy)] => {
                        edge(Weight::Heavy, true)
                    }
                    [Some(_), Some(_)] => edge(Weight::Light, true),
                }
            };
            let span = if forward { (inner, along) } else { (0, inner) };
            rectangles.push(rectangle(horizontal, span, *stroke));
        }
    }
    rectangles
}

/// The lines of U+2500 to U+257F towards the upper, right, lower and left edge:
/// 0 is none, 1 light, 2 heavy, 3 double. Derived from the Unicode names;
/// `0000` marks the characters that `shape` handles on its own.
#[rustfmt::skip]
const LINES: [&str; 128] = [
    "0101", "0202", "1010", "2020", "0000", "0000", "0000", "0000", // ─━│┃┄┅┆┇
    "0000", "0000", "0000", "0000", "0110", "0210", "0120", "0220", // ┈┉┊┋┌┍┎┏
    "0011", "0012", "0021", "0022", "1100", "1200", "2100", "2200", // ┐┑┒┓└┕┖┗
    "1001", "1002", "2001", "2002", "1110", "1210", "2110", "1120", // ┘┙┚┛├┝┞┟
    "2120", "2210", "1220", "2220", "1011", "1012", "2011", "1021", // ┠┡┢┣┤┥┦┧
    "2021", "2012", "1022", "2022", "0111", "0112", "0211", "0212", // ┨┩┪┫┬┭┮┯
    "0121", "0122", "0221", "0222", "1101", "1102", "1201", "1202", // ┰┱┲┳┴┵┶┷
    "2101", "2102", "2201", "2202", "1111", "1112", "1211", "1212", // ┸┹┺┻┼┽┾┿
    "2111", "1121", "2121", "2112", "2211", "1122", "1221", "2212", // ╀╁╂╃╄╅╆╇
    "1222", "2122", "2221", "2222", "0000", "0000", "0000", "0000", // ╈╉╊╋╌╍╎╏
    "0303", "3030", "0310", "0130", "0330", "0013", "0031", "0033", // ═║╒╓╔╕╖╗
    "1300", "3100", "3300", "1003", "3001", "3003", "1310", "3130", // ╘╙╚╛╜╝╞╟
    "3330", "1013", "3031", "3033", "0313", "0131", "0333", "1303", // ╠╡╢╣╤╥╦╧
    "3101", "3303", "1313", "3131", "3333", "0000", "0000", "0000", // ╨╩╪╫╬╭╮╯
    "0000", "0000", "0000", "0000", "0001", "1000", "0100", "0010", // ╰╱╲╳╴╵╶╷
    "0002", "2000", "0200", "0020", "0201", "1020", "0102", "2010", // ╸╹╺╻╼╽╾╿
];
