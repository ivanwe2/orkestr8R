/// Area of a circle with radius `r`.
pub fn circle_area(r: f64) -> f64 {
    std::f64::consts::PI * r * r
}

/// Area of a square with side `side`.
pub fn square_area(side: f64) -> f64 {
    side * side
}

/// Area of a rectangle with width `w` and height `h`.
pub fn rect_area(w: f64, h: f64) -> f64 {
    w * h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_area_of_two() {
        assert!((circle_area(2.0) - 4.0 * std::f64::consts::PI).abs() < 1e-9);
    }

    #[test]
    fn square_area_of_three() {
        assert!((square_area(3.0) - 9.0).abs() < 1e-9);
    }

    #[test]
    fn rect_area_of_two_by_five() {
        assert!((rect_area(2.0, 5.0) - 10.0).abs() < 1e-9);
    }
}