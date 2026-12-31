use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sort {
    Manual,
    Priority,
    Date,
}

impl Sort {
    pub(crate) fn sort_rows(self, snapshot: &Snapshot, today: &str, end: &str, rows: &mut [usize]) {
        rows.sort_by_key(|&index| {
            let task = &snapshot.tasks[index];
            let completed = task.completed();
            let rank = if self == Self::Manual || completed {
                snapshot.order.get(&task.id).copied()
            } else {
                None
            };
            let priority = if self == Self::Date || completed {
                0
            } else {
                task.fields.priority
            };
            let date = if completed {
                None
            } else {
                task.fields.due.as_deref()
            };
            (
                group(task, today, end),
                rank,
                priority,
                date,
                std::cmp::Reverse(task.id),
            )
        });
    }
}

pub(crate) fn group(task: &Task, today: &str, end: &str) -> usize {
    if task.completed() {
        return 6;
    }
    if task.fields.pinned {
        return 0;
    }
    match task.due_day() {
        Some(day) if day < today => 1,
        Some(day) if day == today => 2,
        Some(day) if day <= end => 3,
        Some(_) => 4,
        None => 5,
    }
}

pub(crate) fn quadrant(task: &Task, today: &str) -> usize {
    let important = task.fields.priority <= 2;
    let urgent = task.due_day().is_some_and(|day| day <= today);
    2 * usize::from(!important) + usize::from(!urgent)
}

pub(crate) fn reorder_group(
    snapshot: &Snapshot,
    sort: Sort,
    today: &str,
    end: &str,
    section: usize,
    ids: &[i64],
) -> Vec<OrderChange> {
    let group = |t: &Task| group(t, today, end);
    // A filtered list only permutes the slots of the visible tasks.
    let mut rows: Vec<_> = snapshot
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, t)| group(t) == section)
        .map(|(i, _)| i)
        .collect();
    sort.sort_rows(snapshot, today, end, &mut rows);
    let mut ranks: Vec<_> = rows
        .iter()
        .filter_map(|&i| snapshot.order.get(&snapshot.tasks[i].id).copied())
        .collect();
    ranks.sort_unstable();
    let next = snapshot.order.values().max().copied().unwrap_or_default() + 1;
    ranks.extend((next..).take(rows.len() - ranks.len()));
    let visible: HashMap<i64, usize> = ids.iter().enumerate().map(|(pos, &id)| (id, pos)).collect();
    let slots = rows
        .iter()
        .zip(&ranks)
        .filter(|(i, _)| visible.contains_key(&snapshot.tasks[**i].id))
        .map(|(_, rank)| *rank)
        .collect::<Vec<_>>();
    rows.into_iter()
        .zip(ranks)
        .map(|(i, rank)| {
            let task = &snapshot.tasks[i];
            let rank = visible.get(&task.id).map_or(rank, |&pos| slots[pos]);
            OrderChange {
                task_id: task.id,
                revision: task.revision,
                before: snapshot.order.get(&task.id).copied(),
                after: Some(rank),
            }
        })
        .collect()
}
