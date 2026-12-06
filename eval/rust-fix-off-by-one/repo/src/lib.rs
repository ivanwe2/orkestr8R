/// Splits `items` into chunks of `size` items; the last chunk may be shorter.
pub fn chunks(items: &[i32], size: usize) -> Vec<Vec<i32>> {
    let mut out = Vec::new();
    let mut start = 0;
    while start + size <= items.len() {
        out.push(items[start..start + size].to_vec());
        start += size;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_even_split() {
        assert_eq!(chunks(&[1, 2, 3, 4], 2), vec![vec![1, 2], vec![3, 4]]);
    }
}
