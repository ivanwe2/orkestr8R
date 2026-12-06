use chunky::chunks;

#[test]
fn the_last_partial_chunk_is_kept() {
    assert_eq!(
        chunks(&[1, 2, 3, 4, 5], 2),
        vec![vec![1, 2], vec![3, 4], vec![5]]
    );
}

#[test]
fn nothing_gives_nothing() {
    assert!(chunks(&[], 3).is_empty());
}

#[test]
fn a_size_bigger_than_the_input_is_one_chunk() {
    assert_eq!(chunks(&[1, 2], 5), vec![vec![1, 2]]);
}
