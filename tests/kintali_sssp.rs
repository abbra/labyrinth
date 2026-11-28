use labyrinth::{WeightedGraph, WeightedGraphError};

struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        self.0
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }
}

fn assert_valid_shortest_path_tree(graph: &WeightedGraph, source: usize) {
    let reference = graph.shortest_paths(source).expect("reference Dijkstra");
    let kintali = graph.shortest_paths_kintali(source).expect("Kintali SSSP");

    assert_eq!(
        kintali.distances, reference.distances,
        "distances disagree for source {source}"
    );
    assert_eq!(kintali.predecessors.len(), graph.vertex_count());
    assert_eq!(kintali.predecessors[source], None);

    for v in 0..graph.vertex_count() {
        let Some(dist_v) = kintali.distances[v] else {
            assert_eq!(kintali.predecessors[v], None);
            continue;
        };
        if v == source {
            assert_eq!(dist_v, 0);
            continue;
        }
        // Follow predecessor chain to source to verify both tightness and acyclicity.
        let mut current = v;
        let mut steps = 0;
        let mut total = 0_u128;
        while current != source {
            steps += 1;
            assert!(
                steps <= graph.vertex_count(),
                "predecessor cycle detected from vertex {v}"
            );
            let (parent, edge_id) = kintali.predecessors[current]
                .expect("reachable non-source vertex must have predecessor");
            let (u, w, weight) = graph.edge(edge_id).expect("valid edge id");
            assert!(
                (u == current && w == parent) || (w == current && u == parent),
                "predecessor edge {edge_id} does not connect {current} and {parent}"
            );
            let dist_parent = kintali.distances[parent].expect("parent must be reachable");
            assert_eq!(
                dist_parent + u128::from(weight),
                kintali.distances[current].unwrap(),
                "predecessor edge {edge_id} is not tight"
            );
            total += u128::from(weight);
            current = parent;
        }
        assert_eq!(total, dist_v);
    }
}

#[test]
fn kintali_handles_single_vertex_and_invalid_source() {
    let graph = WeightedGraph::new(1);
    assert_valid_shortest_path_tree(&graph, 0);
    assert!(matches!(
        graph.shortest_paths_kintali(1),
        Err(WeightedGraphError::VertexOutOfRange { vertex: 1, .. })
    ));
}

#[test]
fn kintali_handles_zero_cycles_parallel_edges_and_disconnected_components() {
    let mut graph = WeightedGraph::new(10);
    graph.add_edge(0, 1, 0).unwrap();
    graph.add_edge(1, 2, 0).unwrap();
    graph.add_edge(2, 0, 0).unwrap();
    graph.add_edge(2, 3, 10).unwrap();
    graph.add_edge(2, 3, 4).unwrap();
    graph.add_edge(3, 4, 0).unwrap();
    graph.add_edge(4, 5, 7).unwrap();
    graph.add_edge(3, 5, 20).unwrap();
    graph.add_edge(5, 5, 0).unwrap();
    graph.add_edge(5, 5, 3).unwrap();
    // Disconnected component
    graph.add_edge(6, 7, 1).unwrap();
    graph.add_edge(7, 8, 0).unwrap();

    for source in 0..10 {
        assert_valid_shortest_path_tree(&graph, source);
    }
}

#[test]
fn kintali_handles_wide_u64_max_weights_and_exponential_scales() {
    let mut graph = WeightedGraph::new(8);
    graph.add_edge(0, 1, u64::MAX).unwrap();
    graph.add_edge(1, 2, u64::MAX).unwrap();
    graph.add_edge(2, 3, 1).unwrap();
    graph.add_edge(3, 4, 1 << 20).unwrap();
    graph.add_edge(4, 5, 1 << 40).unwrap();
    graph.add_edge(5, 6, 1 << 60).unwrap();
    graph.add_edge(0, 7, 5).unwrap();
    graph.add_edge(7, 4, 1 << 35).unwrap();

    assert_valid_shortest_path_tree(&graph, 0);
    assert_valid_shortest_path_tree(&graph, 6);
}

#[test]
fn kintali_matches_dijkstra_across_random_multigraphs() {
    let mut rng = Rng(0xDEAD_BEEF_9876_5432);
    for case in 0..40 {
        let n = 4 + (case % 45);
        let m = (n / 2) + rng.gen_range(n * 4 + 1);
        let mut graph = WeightedGraph::new(n);
        for _ in 0..m {
            let u = rng.gen_range(n);
            let v = rng.gen_range(n);
            let w = match rng.gen_range(8) {
                0 => 0,
                1 => 1,
                2 => 1_u64 << rng.gen_range(40),
                _ => (rng.next_u64() % 100_000) + 1,
            };
            graph.add_edge(u, v, w).unwrap();
        }
        assert_valid_shortest_path_tree(&graph, rng.gen_range(n));
    }
}
