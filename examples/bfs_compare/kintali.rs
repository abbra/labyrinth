//! Kintali deterministic SSSP wired into the maze comparison benchmark.

use std::collections::VecDeque;

use labyrinth::{Cell, Maze, WeightedGraph};

fn weighted_graph(maze: &Maze) -> WeightedGraph {
    let mut graph = WeightedGraph::new(maze.cells().len());
    for (cell, &kind) in maze.cells().iter().enumerate() {
        if kind == Cell::Wall {
            continue;
        }
        for &next in maze.neighbours(cell) {
            if next > cell && maze.cells()[next] != Cell::Wall {
                graph
                    .add_edge(cell, next, 1)
                    .expect("maze neighbours are in range");
            }
        }
    }
    graph
}

fn source_distances(index: &labyrinth::KintaliIndex, source: usize) -> Vec<Option<u128>> {
    index
        .shortest_paths(source)
        .expect("maze source is in range")
        .distances
}

pub(super) fn solve(maze: &Maze) -> Option<Vec<usize>> {
    let index = weighted_graph(maze).prepare_kintali();
    let mut goals = vec![false; maze.cells().len()];
    for &goal in maze.goals() {
        goals[goal] = true;
    }
    let mut route = vec![maze.start()];
    let mut source = maze.start();
    for _ in maze.goals() {
        let distance = source_distances(&index, source);
        let mut parent = vec![usize::MAX; distance.len()];
        parent[source] = source;
        let mut queue = VecDeque::from([source]);
        let mut target = None;
        while let Some(cell) = queue.pop_front() {
            if target.is_none() && goals[cell] {
                target = Some(cell);
            }
            let Some(cell_dist) = distance[cell] else {
                continue;
            };
            for &next in maze.neighbours(cell) {
                if parent[next] == usize::MAX && distance[next] == Some(cell_dist + 1) {
                    parent[next] = cell;
                    queue.push_back(next);
                }
            }
        }
        let goal = target?;
        let leg = route.len();
        let mut cell = goal;
        while cell != source {
            route.push(cell);
            cell = parent[cell];
        }
        route[leg..].reverse();
        goals[goal] = false;
        source = goal;
    }
    Some(route)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{nearest_goal_bfs, square_maze};

    #[test]
    fn tied_targets_and_tied_prefixes() {
        let maze = square_maze(3, b"G...S...G");
        assert_eq!(solve(&maze), nearest_goal_bfs(&maze));
    }

    #[test]
    fn labels_beyond_goal_and_disconnected_goal() {
        let maze = square_maze(3, b"SG.###..G");
        let index = weighted_graph(&maze).prepare_kintali();
        assert_eq!(
            &source_distances(&index, 0)[..3],
            &[Some(0), Some(1), Some(2)]
        );
        assert_eq!(solve(&maze), None);
    }
}
