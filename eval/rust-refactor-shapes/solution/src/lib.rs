/// A shape whose area can be computed.
pub enum Shape {
    Circle { r: f64 },
    Square { side: f64 },
    Rect { w: f64, h: f64 },
}

impl Shape {
    /// The area of this shape.
    pub fn area(&self) -> f64 {
        match self {
            Shape::Circle { r } => std::f64::consts::PI * r * r,
            Shape::Square { side } => side * side,
            Shape::Rect { w, h } => w * h,
        }
    }
}

/// Area of a circle with radius `r`.
pub fn circle_area(r: f64) -> f64 {
    Shape::Circle { r }.area()
}

/// Area of a square with side `side`.
pub fn square_area(side: f64) -> f64 {
    Shape::Square { side }.area()
}

/// Area of a rectangle with width `w` and height `h`.
pub fn rect_area(w: f64, h: f64) -> f64 {
    Shape::Rect { w, h }.area()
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