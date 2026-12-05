// 官方插件共用 UI 小套件（plugins/_shared/ui.tsx）的行为。
import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { Button, EmptyState, Field, Input, Modal, Select, Tabs, Textarea, Tooltip } from "@ccpanes/ui";

describe("@ccpanes/ui", () => {
  it("Button maps variant / size and disables while loading", () => {
    const onClick = vi.fn();
    render(
      <>
        <Button variant="primary" onClick={onClick}>Go</Button>
        <Button loading onClick={onClick}>Busy</Button>
      </>,
    );
    const go = screen.getByRole("button", { name: "Go" });
    expect(go.dataset.variant).toBe("primary");
    expect(go.getAttribute("type")).toBe("button");
    fireEvent.click(go);
    const busy = screen.getByRole("button", { name: "Busy" });
    expect(busy).toHaveProperty("disabled", true);
    expect(busy.getAttribute("aria-busy")).toBe("true");
    fireEvent.click(busy);
    expect(onClick).toHaveBeenCalledOnce();
  });

  it("Field labels Input / Textarea; Select reports the chosen value", () => {
    const onChange = vi.fn();
    render(
      <>
        <Field label="Name" hint="shown in the list"><Input defaultValue="a" /></Field>
        <Textarea aria-label="Body" defaultValue="b" />
        <Select aria-label="Model" value="" placeholder="Pick" options={[{ value: "x", label: "X" }, { value: "y", label: "Y" }]} onChange={onChange} />
      </>,
    );
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("a");
    expect(screen.getByLabelText("Body").className).toContain("ccpui-textarea");
    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "y" } });
    expect(onChange).toHaveBeenCalledWith("y");
  });

  it("Modal renders into body, focuses inside and closes on Escape / overlay click", () => {
    const onClose = vi.fn();
    render(
      <Modal open onClose={onClose} title="Create" description="desc" footer={<Button>OK</Button>}>
        <Input aria-label="field" />
      </Modal>,
    );
    const dialog = screen.getByRole("dialog", { name: "Create" });
    expect(dialog.parentElement?.parentElement).toBe(document.body);
    expect(document.activeElement).toBe(screen.getByLabelText("field"));
    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.mouseDown(dialog.parentElement!);
    expect(onClose).toHaveBeenCalledTimes(2);
    fireEvent.mouseDown(dialog);
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("Modal renders nothing when closed", () => {
    render(<Modal open={false} onClose={() => {}} title="Hidden" />);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("Tabs switch by click and arrow keys", () => {
    function Demo() {
      const [tab, setTab] = useState("a");
      return <Tabs value={tab} onChange={setTab} items={[{ value: "a", label: "A" }, { value: "b", label: "B" }]} />;
    }
    render(<Demo />);
    expect(screen.getByRole("tab", { name: "A" }).getAttribute("aria-selected")).toBe("true");
    fireEvent.click(screen.getByRole("tab", { name: "B" }));
    expect(screen.getByRole("tab", { name: "B" }).getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(screen.getByRole("tablist"), { key: "ArrowRight" });
    expect(screen.getByRole("tab", { name: "A" }).getAttribute("aria-selected")).toBe("true");
  });

  it("Tooltip and EmptyState render their content", () => {
    render(
      <>
        <Tooltip content="More info"><span>i</span></Tooltip>
        <EmptyState title="Nothing here" description="Add one" action={<Button>Add</Button>} />
      </>,
    );
    expect(screen.getByRole("tooltip").textContent).toBe("More info");
    expect(screen.getByText("Nothing here")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Add" })).toBeTruthy();
  });
});
