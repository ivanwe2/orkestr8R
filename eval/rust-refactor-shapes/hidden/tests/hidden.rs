use shapes::{circle_area, rect_area, square_area, Shape};

#[test]
fn circle_area_via_shape() {
    assert!((Shape::Circle { r: 2.0 }.area() - 4.0 * std::f64::consts::PI).abs() < 1e-9);
}

#[test]
fn square_area_via_shape() {
    assert!((Shape::Square { side: 3.0 }.area() - 9.0).abs() < 1e-9);
}

#[test]
fn rect_area_via_shape() {
    assert!((Shape::Rect { w: 2.0, h: 5.0 }.area() - 10.0).abs() < 1e-9);
}

#[test]
fn the_old_functions_still_work() {
    assert!((circle_area(2.0) - 4.0 * std::f64::consts::PI).abs() < 1e-9);
    assert!((square_area(3.0) - 9.0).abs() < 1e-9);
    assert!((rect_area(2.0, 5.0) - 10.0).abs() < 1e-9);
}

#[test]
fn the_old_functions_agree_with_the_shape() {
    assert!((circle_area(2.0) - Shape::Circle { r: 2.0 }.area()).abs() < 1e-9);
    assert!((square_area(3.0) - Shape::Square { side: 3.0 }.area()).abs() < 1e-9);
    assert!((rect_area(2.0, 5.0) - Shape::Rect { w: 2.0, h: 5.0 }.area()).abs() < 1e-9);
}