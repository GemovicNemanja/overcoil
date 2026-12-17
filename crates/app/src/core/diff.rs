//! A line diff of two versions of a command file, for a changed version's page in the decision
//! window (`spec/design/core-screens.md`, approve changed): every line of both versions in order,
//! each kept, removed or added, from their longest common subsequence, and the hunks the page
//! shows of it: each changed line with the kept lines around it.

/// Whether a line is in both versions, only the earlier one or only the later one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Same,
    Removed,
    Added,
}

/// One line of the diff: what happened to it, and its index in the version it comes from (the
/// earlier one for a removed line, the later one otherwise).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DiffLine {
    pub change: Change,
    pub index: usize,
}

/// The largest comparison a changed version's page makes line by line: when the lines the two
/// versions don't share at either end multiply past this, every one of them is shown removed and
/// then added, so the page still shows every line that changed without the table's cost.
pub(crate) const MAX_CELLS: usize = 4_000_000;

/// How many kept lines a hunk shows before and after the lines that changed, as the canvas's
/// diffs do.
pub(crate) const CONTEXT: usize = 1;

/// The diff of `before` against `after`.
pub(crate) fn lines(before: &[&str], after: &[&str]) -> Vec<DiffLine> {
    // Lines both ends share are kept as they are, so only the middle is compared.
    let prefix = before
        .iter()
        .zip(after.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = before[prefix..]
        .iter()
        .rev()
        .zip(after[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old = &before[prefix..before.len() - suffix];
    let new = &after[prefix..after.len() - suffix];
    let rows = old.len() + 1;
    let columns = new.len() + 1;
    let mut out: Vec<DiffLine> = (0..prefix)
        .map(|index| DiffLine {
            change: Change::Same,
            index,
        })
        .collect();
    let shift = after.len() - suffix;
    let kept_after = (0..suffix).map(|offset| DiffLine {
        change: Change::Same,
        index: shift + offset,
    });
    if rows
        .checked_mul(columns)
        .is_none_or(|cells| cells > MAX_CELLS)
    {
        out.extend((0..old.len()).map(|i| DiffLine {
            change: Change::Removed,
            index: prefix + i,
        }));
        out.extend((0..new.len()).map(|j| DiffLine {
            change: Change::Added,
            index: prefix + j,
        }));
        out.extend(kept_after);
        return out;
    }
    // `table[i * columns + j]` is the length of the longest common subsequence of `old[i..]`
    // and `new[j..]`.
    let mut table = vec![0u32; rows * columns];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            table[i * columns + j] = if old[i] == new[j] {
                table[(i + 1) * columns + j + 1] + 1
            } else {
                table[(i + 1) * columns + j].max(table[i * columns + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            out.push(DiffLine {
                change: Change::Same,
                index: prefix + j,
            });
            i += 1;
            j += 1;
        } else if i < old.len()
            && (j == new.len() || table[(i + 1) * columns + j] >= table[i * columns + j + 1])
        {
            // On a tie the removal comes first, before the addition that replaces it, as a
            // reader expects.
            out.push(DiffLine {
                change: Change::Removed,
                index: prefix + i,
            });
            i += 1;
        } else {
            out.push(DiffLine {
                change: Change::Added,
                index: prefix + j,
            });
            j += 1;
        }
    }
    out.extend(kept_after);
    out
}

/// One row of the hunks a page shows: a line of the diff, or the gap between two hunks, where
/// kept lines are left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HunkRow {
    Line(DiffLine),
    /// Kept lines left out between two hunks; the index of the first, in the later version.
    Gap(usize),
}

/// The hunks of `diff`: each run of changed lines with up to `context` kept lines before and
/// after it, two runs whose kept lines between them a gap would hide no more than one of joined
/// into one hunk, and a gap row between hunks. Kept lines before the first hunk and after the
/// last are left out with no gap row, as the canvas's diffs draw it. A diff with no change has no
/// hunk.
pub(crate) fn hunks(diff: &[DiffLine], context: usize) -> Vec<HunkRow> {
    let changed: Vec<usize> = diff
        .iter()
        .enumerate()
        .filter(|(_, line)| line.change != Change::Same)
        .map(|(position, _)| position)
        .collect();
    let (Some(&first), Some(&last)) = (changed.first(), changed.last()) else {
        return Vec::new();
    };
    // Every position a hunk shows: each changed line and the kept lines within `context` of one.
    let mut shown = vec![false; diff.len()];
    for &position in &changed {
        let from = position.saturating_sub(context);
        let to = (position + context).min(diff.len() - 1);
        for slot in shown.iter_mut().take(to + 1).skip(from) {
            *slot = true;
        }
    }
    // A gap that would hide a single kept line shows it instead: the gap's row would take its
    // place and say less.
    let mut position = first;
    while position < last {
        if !shown[position] {
            let end = (position..diff.len())
                .find(|&next| shown[next])
                .unwrap_or(diff.len());
            if end - position == 1 {
                shown[position] = true;
            }
            position = end;
        } else {
            position += 1;
        }
    }
    let start = first.saturating_sub(context);
    let end = (last + context).min(diff.len() - 1);
    let mut rows = Vec::new();
    let mut in_gap = false;
    for (position, line) in diff.iter().enumerate().take(end + 1).skip(start) {
        if shown[position] {
            rows.push(HunkRow::Line(*line));
            in_gap = false;
        } else if !in_gap {
            rows.push(HunkRow::Gap(line.index));
            in_gap = true;
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(before: &[&str], after: &[&str]) -> Vec<String> {
        lines(before, after)
            .into_iter()
            .map(|line| match line.change {
                Change::Same => format!(" {}", after[line.index]),
                Change::Removed => format!("-{}", before[line.index]),
                Change::Added => format!("+{}", after[line.index]),
            })
            .collect()
    }

    #[test]
    fn a_changed_line_is_removed_then_added_and_the_rest_is_kept() {
        let before = ["set -eu", "curl v1", "  -H auth", "mv a b"];
        let after = ["set -eu", "curl v2", "  -H auth", "  --retry 2", "mv a b"];
        assert_eq!(
            render(&before, &after),
            [
                " set -eu",
                "-curl v1",
                "+curl v2",
                "   -H auth",
                "+  --retry 2",
                " mv a b"
            ]
        );
    }

    #[test]
    fn identical_versions_have_no_change_and_empty_sides_are_all_one_way() {
        let same = ["a", "b"];
        assert!(
            lines(&same, &same)
                .iter()
                .all(|line| line.change == Change::Same)
        );
        assert_eq!(render(&[], &["a", "b"]), ["+a", "+b"]);
        assert_eq!(render(&["a", "b"], &[]), ["-a", "-b"]);
    }

    #[test]
    fn every_line_of_both_versions_appears_once_in_order() {
        let before = ["a", "x", "b", "y", "c"];
        let after = ["a", "b", "z", "c", "w"];
        let diff = lines(&before, &after);
        let kept_or_added: Vec<usize> = diff
            .iter()
            .filter(|line| line.change != Change::Removed)
            .map(|line| line.index)
            .collect();
        let kept_or_removed = diff
            .iter()
            .filter(|line| line.change != Change::Added)
            .count();
        assert_eq!(kept_or_added, (0..after.len()).collect::<Vec<_>>());
        assert_eq!(kept_or_removed, before.len());
    }

    #[test]
    fn versions_past_the_bound_show_every_middle_line_removed_then_added() {
        let mut before: Vec<String> = (0..2_100).map(|n| format!("a{n}")).collect();
        let mut after: Vec<String> = (0..2_100).map(|n| format!("b{n}")).collect();
        before.insert(0, "kept".to_owned());
        after.insert(0, "kept".to_owned());
        before.push("end".to_owned());
        after.push("end".to_owned());
        let before: Vec<&str> = before.iter().map(String::as_str).collect();
        let after: Vec<&str> = after.iter().map(String::as_str).collect();
        let diff = lines(&before, &after);
        assert_eq!(diff.len(), 2 + 2 * 2_100);
        assert_eq!(diff[0].change, Change::Same);
        assert!(
            diff[1..=2_100]
                .iter()
                .all(|line| line.change == Change::Removed)
        );
        assert!(
            diff[2_101..=4_200]
                .iter()
                .all(|line| line.change == Change::Added)
        );
        assert_eq!(diff[4_201].change, Change::Same);
        assert_eq!(diff[4_201].index, after.len() - 1);
    }

    fn rendered_hunks(before: &[&str], after: &[&str], context: usize) -> Vec<String> {
        hunks(&lines(before, after), context)
            .into_iter()
            .map(|row| match row {
                HunkRow::Gap(_) => "~".to_owned(),
                HunkRow::Line(line) => match line.change {
                    Change::Same => format!(" {}", after[line.index]),
                    Change::Removed => format!("-{}", before[line.index]),
                    Change::Added => format!("+{}", after[line.index]),
                },
            })
            .collect()
    }

    #[test]
    fn a_hunk_shows_one_kept_line_around_a_change_and_none_beyond() {
        let before = [
            "---",
            "name: a",
            "tags: [x]",
            "params:",
            "---",
            "",
            "## Run",
        ];
        let after = [
            "---",
            "name: a",
            "tags: [x]",
            "schedule:",
            "  - timing: weekly",
            "params:",
            "---",
            "",
            "## Run",
        ];
        assert_eq!(
            rendered_hunks(&before, &after, CONTEXT),
            [
                " tags: [x]",
                "+schedule:",
                "+  - timing: weekly",
                " params:"
            ]
        );
    }

    #[test]
    fn hunks_far_apart_are_parted_by_a_gap_and_near_ones_are_joined() {
        let before = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let far = ["A", "b", "c", "d", "e", "f", "g", "H"];
        assert_eq!(
            rendered_hunks(&before, &far, 1),
            ["-a", "+A", " b", "~", " g", "-h", "+H"]
        );
        // Three kept lines between two changes: a gap would hide only the middle one, so it
        // shows.
        let near = ["A", "b", "c", "d", "E", "f", "g", "h"];
        assert_eq!(
            rendered_hunks(&before, &near, 1),
            ["-a", "+A", " b", " c", " d", "-e", "+E", " f"]
        );
    }

    #[test]
    fn a_diff_with_no_change_has_no_hunk_and_every_change_is_in_one() {
        let same = ["a", "b"];
        assert!(hunks(&lines(&same, &same), CONTEXT).is_empty());
        let before = ["a", "x", "b", "c", "d", "e", "y", "c", "w"];
        let after = ["a", "b", "z", "c", "d", "e", "f", "c", "q", "w"];
        let diff = lines(&before, &after);
        let rows = hunks(&diff, CONTEXT);
        let changed_in_rows = rows
            .iter()
            .filter(|row| matches!(row, HunkRow::Line(line) if line.change != Change::Same))
            .count();
        let changed = diff
            .iter()
            .filter(|line| line.change != Change::Same)
            .count();
        assert_eq!(changed_in_rows, changed);
    }
}
