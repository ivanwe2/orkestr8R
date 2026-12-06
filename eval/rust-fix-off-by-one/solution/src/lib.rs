/// Splits `items` into chunks of `size` items; the last chunk may be shorter.
pub fn chunks(items: &[i32], size: usize) -> Vec<Vec<i32>> {
    items.chunks(size).map(<[i32]>::to_vec).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_even_split() {
        assert_eq!(chunks(&[1, 2, 3, 4], 2), vec![vec![1, 2], vec![3, 4]]);
    }
}
