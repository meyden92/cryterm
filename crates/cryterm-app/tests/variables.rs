use std::collections::BTreeMap;

use cryterm_app::{fill, variables};

#[test]
fn finds_each_variable_once_in_the_order_of_the_text() {
    let long = format!("[[{}]]", "a".repeat(50));
    for (command, expected) in [
        (
            "docker logs -n [[lines]] [[container]]",
            vec!["lines", "container"],
        ),
        ("cp [[b]] [[a]] && rm [[b]]", vec!["b", "a"]),
        ("[[name]] [[Name]]", vec!["name", "Name"]),
        ("[[größe]] [[a-1_b]]", vec!["größe", "a-1_b"]),
        ("[[[x]]] [[y]]]] [[ [[z]]", vec!["x", "y", "z"]),
        ("one\n[[two]]\n", vec!["two"]),
        (&long, vec![&long[2..52]]),
    ] {
        assert_eq!(variables(command), expected, "{command}");
    }
}

#[test]
fn leaves_everything_else_alone() {
    let too_long = format!("[[{}]]", "a".repeat(51));
    let values = BTreeMap::from([("x", "1"), ("f", "1"), ("a", "1"), ("alpha", "1")]);
    let values = values
        .into_iter()
        .map(|(name, value)| (name.into(), value.into()));
    let values = values.collect();
    for command in [
        "[[ -f x ]]",
        "tr -d '[[:alpha:]]'",
        "[[1a]]",
        "[[_a]]",
        "[[-a]]",
        "[[]]",
        "[[a b]]",
        "[[a]",
        "[a]]",
        "[[a",
        "docker inspect -f '{{range .Mounts}}{{.Source}}{{end}}'",
        "",
        &too_long,
    ] {
        assert_eq!(variables(command), Vec::<&str>::new(), "{command}");
        assert_eq!(fill(command, &values), command);
    }
}

#[test]
fn puts_in_values_as_they_are() {
    let values = [
        ("a", r#"$HOME "it's" \n *.log"#),
        ("b", "[[a]]"),
        ("c", "Äpfel 🍏"),
    ];
    let values = values.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let values = BTreeMap::from(values);
    for (command, expected) in [
        ("[[a]]", r#"$HOME "it's" \n *.log"#),
        ("[[b]] [[c]]", "[[a]] Äpfel 🍏"),
        ("[[c]]/[[c]]\n", "Äpfel 🍏/Äpfel 🍏\n"),
        ("[[missing]] [[C]] ü", "[[missing]] [[C]] ü"),
        ("[[[b]]]", "[[[a]]]"),
    ] {
        assert_eq!(fill(command, &values), expected, "{command}");
    }
}
