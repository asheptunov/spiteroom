//! Ordering renames so that each name is free by the time it is needed.

/// Split a graph into strongly connected components (Tarjan's algorithm).
///
/// `needs[a]` lists what must move before `a`. A component comes after
/// everything it needs. One with several members is a cycle of names.
pub(super) fn components(needs: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNSEEN: usize = usize::MAX;
    let mut order = vec![UNSEEN; needs.len()];
    let mut low = vec![0; needs.len()];
    let mut open = vec![false; needs.len()];
    let (mut stack, mut result, mut next) = (Vec::new(), Vec::new(), 0);
    for root in 0..needs.len() {
        // An explicit stack, because a batch can form one long chain.
        let mut work = Vec::new();
        if order[root] == UNSEEN {
            work.push((root, 0));
        }
        while let Some((node, edge)) = work.pop() {
            if edge == 0 {
                (order[node], low[node], open[node]) = (next, next, true);
                next += 1;
                stack.push(node);
            } else {
                let child = needs[node][edge - 1];
                if open[child] {
                    low[node] = low[node].min(low[child]);
                }
            }
            if let Some(&child) = needs[node].get(edge) {
                work.push((node, edge + 1));
                if order[child] == UNSEEN {
                    work.push((child, 0));
                }
                continue;
            }
            if low[node] == order[node] {
                let start = stack.iter().rposition(|&n| n == node).unwrap_or(0);
                let mut component = stack.split_off(start);
                for &n in &component {
                    open[n] = false;
                }
                component.sort_unstable();
                result.push(component);
            }
        }
    }
    result
}

#[test]
fn components_come_after_what_they_need() {
    assert_eq!(components(&[]), Vec::<Vec<usize>>::new());
    // 0 needs 1 needs 2, and 3 stands alone.
    let chain = [vec![1], vec![2], vec![], vec![]];
    assert_eq!(components(&chain), [[2], [1], [0], [3]]);
    // 0 and 1 swap, and 2 waits for them.
    let swap = [vec![1], vec![0], vec![0]];
    assert_eq!(components(&swap), [vec![0, 1], vec![2]]);
    let three = [vec![1], vec![2], vec![0]];
    assert_eq!(components(&three), [[0, 1, 2]]);
    let long: Vec<_> = (0..100_000)
        .map(|i| if i < 99_999 { vec![i + 1] } else { vec![] })
        .collect();
    assert_eq!(components(&long).len(), 100_000);
}
