import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Progress } from "./progress";

describe("Progress", () => {
  it("translates the indicator according to the value", () => {
    render(<Progress value={25} />);

    const indicator = document.querySelector('[data-slot="progress-indicator"]');
    expect(indicator).toHaveStyle({ transform: "translateX(-75%)" });
  });
});
