use cryterm_vault::{
    Layout::{self, Split, Terminal},
    LayoutPart, Side,
    SplitAxis::{self, Horizontal, Vertical},
};

fn split<const N: usize>(axis: SplitAxis, parts: [(u16, Layout<char>); N]) -> Layout<char> {
    let parts = parts.map(|(share, layout)| LayoutPart { share, layout });
    Split {
        axis,
        parts: parts.into(),
    }
}

/// a | (b above c) | d
fn nested() -> Layout<char> {
    let middle = split(Vertical, [(700, Terminal('b')), (300, Terminal('c'))]);
    split(
        Horizontal,
        [(250, Terminal('a')), (250, middle), (500, Terminal('d'))],
    )
}

#[test]
fn a_new_terminal_gets_half_of_the_one_beside_it() {
    for (side, axis, expected) in [
        (Side::Left, Horizontal, ['b', 'a']),
        (Side::Right, Horizontal, ['a', 'b']),
        (Side::Above, Vertical, ['b', 'a']),
        (Side::Below, Vertical, ['a', 'b']),
    ] {
        let mut layout = Terminal('a');
        layout.insert(|_| true, side, Terminal('b'));
        let expected = expected.map(|terminal| (500, Terminal(terminal)));
        assert_eq!(layout, split(axis, expected));
    }
}

#[test]
fn a_split_never_contains_one_along_the_same_axis() {
    let mut layout = nested();
    layout.insert(|&terminal| terminal == 'd', Side::Left, Terminal('e'));
    let Split { parts, .. } = &layout else {
        panic!("one terminal is left");
    };
    let shares: Vec<_> = parts.iter().map(|part| part.share).collect();
    assert_eq!(shares, [250, 250, 250, 250]);
    assert_eq!(layout.terminals().collect::<String>(), "abced");

    // The same for a whole tab that is put there.
    let pair = split(Vertical, [(400, Terminal('x')), (600, Terminal('y'))]);
    let mut layout = nested();
    layout.insert(|&terminal| terminal == 'b', Side::Below, pair);
    let middle = [(350, 'b'), (140, 'x'), (210, 'y'), (300, 'c')];
    let middle = split(Vertical, middle.map(|(share, t)| (share, Terminal(t))));
    let expected = [(250, Terminal('a')), (250, middle), (500, Terminal('d'))];
    assert_eq!(layout, split(Horizontal, expected));
}

#[test]
fn inserts_only_once_and_only_beside_what_is_there() {
    let mut layout = split(Horizontal, [(500, Terminal('a')), (500, Terminal('a'))]);
    layout.insert(|&terminal| terminal == 'a', Side::Right, Terminal('b'));
    assert_eq!(layout.terminals().collect::<String>(), "aba");

    let mut layout = nested();
    layout.insert(|_| false, Side::Right, Terminal('b'));
    assert_eq!(layout, nested());
}

#[test]
fn what_is_left_shares_the_space_in_the_same_ratio() {
    let layout = nested().without(|&terminal| terminal == 'a').unwrap();
    let middle = split(Vertical, [(700, Terminal('b')), (300, Terminal('c'))]);
    let expected = [(333, middle), (667, Terminal('d'))];
    assert_eq!(layout, split(Horizontal, expected));

    let layout = nested().without(|&terminal| "ad".contains(terminal));
    let expected = [(700, Terminal('b')), (300, Terminal('c'))];
    assert_eq!(layout, Some(split(Vertical, expected)));

    let layout = nested().without(|&terminal| terminal != 'c');
    assert_eq!(layout, Some(Terminal('c')));
    assert_eq!(nested().without(|_| true), None);
}

#[test]
fn what_moves_up_joins_a_split_along_the_same_axis() {
    let row = split(Horizontal, [(500, Terminal('b')), (500, Terminal('c'))]);
    let column = split(Vertical, [(500, row), (500, Terminal('d'))]);
    let layout = split(Horizontal, [(400, Terminal('a')), (600, column)]);
    let layout = layout.without(|&terminal| terminal == 'd');
    let expected = [(400, 'a'), (300, 'b'), (300, 'c')];
    let expected = expected.map(|(share, terminal)| (share, Terminal(terminal)));
    assert_eq!(layout, Some(split(Horizontal, expected)));
}

#[test]
fn shares_add_up_after_every_change() {
    let mut layout = Terminal(0);
    let sides = [Side::Right, Side::Right, Side::Below, Side::Left];
    for new in 1..32 {
        let beside = new / 2;
        layout.insert(|&it| it == beside, sides[new % 4], Terminal(new));
        check(&layout);
    }
    assert_eq!(layout.terminals().count(), 32);
    for gone in 0..31 {
        layout = layout.without(|&it| it == gone).unwrap();
        check(&layout);
    }
    assert_eq!(layout, Terminal(31));
}

fn check(layout: &Layout<usize>) {
    let Split { axis, parts } = layout else {
        return;
    };
    assert!(parts.len() > 1);
    let sum: u16 = parts.iter().map(|part| part.share).sum();
    assert_eq!(sum, 1000);
    for part in parts {
        assert!(!matches!(&part.layout, Split { axis: inner, .. } if inner == axis));
        check(&part.layout);
    }
}

#[test]
fn keeps_its_form_when_the_terminals_change() {
    let upper = nested().map(|terminal| terminal.to_ascii_uppercase());
    assert_eq!(upper.terminals().collect::<String>(), "ABCD");
    assert_eq!(
        upper.map(|terminal| terminal.to_ascii_lowercase()),
        nested()
    );
}

/// Also if it is much deeper than `serde_json` reads by itself.
#[test]
fn can_be_read_again_however_deep_it_is() {
    let deep = (0..200).fold(Terminal('z'), |layout, depth| {
        let axis = [Horizontal, Vertical][depth % 2];
        split(axis, [(300, Terminal('a')), (700, layout)])
    });
    for layout in [Terminal('a'), nested(), deep] {
        let json = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<Layout<char>>(&json).unwrap(), layout);
    }
}

#[test]
fn refuses_a_list_that_is_not_one_layout() {
    let split = r#"{"Split":{"axis":"Vertical","shares":[500,500]}}"#;
    let terminal = r#"{"Terminal":"a"}"#;
    for nodes in [
        vec![],
        vec![terminal, terminal],
        vec![split, terminal],
        vec![terminal, split, terminal, terminal],
        vec![terminal, terminal, split],
    ] {
        let json = format!("[{}]", nodes.join(","));
        assert!(
            serde_json::from_str::<Layout<char>>(&json).is_err(),
            "{json}"
        );
    }
}
