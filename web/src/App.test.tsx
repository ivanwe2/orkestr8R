import { render, screen } from "@testing-library/react";
import { App } from "./App";

test("the page has the name on it", () => {
  render(<App />);
  expect(screen.getByRole("heading", { name: "orkestr8R" })).toBeInTheDocument();
});
