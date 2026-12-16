import { useState } from "react";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type { AccountDirSettings } from "@/types";
import AccountDirsSection from "./AccountDirsSection";
import { accountDirError, accountPointerError } from "./accountDirRules";

// 动态 key 绕过字面量类型。
const t = (key: string, options: Record<string, unknown> = {}) =>
  i18n.t(`settings:accountDirs.${key}` as "settings:accountDirs.title", options);

function setup(initial: AccountDirSettings = { clis: {} }) {
  const onChange = vi.fn();
  function Harness() {
    const [value, setValue] = useState(initial);
    return <AccountDirsSection value={value} onChange={(next) => { onChange(next); setValue(next); }} />;
  }
  render(<Harness />);
  return { onChange, user: userEvent.setup() };
}

describe("accountDirRules", () => {
  it("accepts absolute, home-relative and single-wildcard paths", () => {
    for (const path of ["~/accounts/*/config", "/srv/acct-*", "C:\\accounts\\*\\config", "~/one"]) {
      expect(accountDirError(path), path).toBeNull();
    }
    expect(accountPointerError("~/accounts/current")).toBeNull();
  });

  it.each([
    ["accounts/a", "notAbsolute"], ["~other/a", "notAbsolute"],
    ["~/a/../..", "parentDir"], ["~/**", "wildcard"], ["~/*/*/a", "wildcard"],
    ["~", "tooBroad"], ["~/", "tooBroad"], ["~/.", "tooBroad"], ["/", "tooBroad"], ["C:\\", "tooBroad"],
  ])("rejects %s", (path, error) => {
    expect(accountDirError(path)).toBe(error);
  });

  it("rejects wildcards in the current account file", () => {
    expect(accountPointerError("~/accounts/*/current")).toBe("pointerWildcard");
  });
});

describe("AccountDirsSection", () => {
  it("adds, deduplicates and removes directories", async () => {
    const { onChange, user } = setup();
    const input = screen.getByLabelText(t("dirs"));
    await user.type(input, "  ~/accounts/*/config {Enter}");
    const added = { clis: { claude: { dirs: ["~/accounts/*/config"], currentAccountFile: null } } };
    expect(onChange).toHaveBeenLastCalledWith(added);
    expect(input).toHaveValue("");

    await user.type(input, "~/accounts/*/config");
    await user.click(screen.getByRole("button", { name: t("add") }));
    expect(onChange).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: t("remove", { dir: "~/accounts/*/config" }) }));
    expect(onChange).toHaveBeenLastCalledWith({ clis: {} });
  });

  it("explains an invalid directory and keeps it out of the draft", async () => {
    const { onChange, user } = setup();
    await user.type(screen.getByLabelText(t("dirs")), "~/**{Enter}");
    expect(screen.getByRole("alert")).toHaveTextContent(t("errors.wildcard"));
    expect(onChange).not.toHaveBeenCalled();
  });

  it("saves the current account file only when editing is finished and valid", async () => {
    const other = { dirs: ["/x"], currentAccountFile: null };
    const { onChange, user } = setup({ clis: { codex: other } });
    const input = screen.getByLabelText(t("pointer"));
    await user.type(input, "current");
    expect(onChange).not.toHaveBeenCalled();
    await user.tab();
    expect(screen.getByRole("alert")).toHaveTextContent(t("errors.notAbsolute"));
    expect(onChange).not.toHaveBeenCalled();

    await user.clear(input);
    await user.type(input, "~/accounts/current{Enter}");
    expect(onChange).toHaveBeenLastCalledWith({
      clis: { codex: other, claude: { dirs: [], currentAccountFile: "~/accounts/current" } },
    });
    await user.clear(input);
    await user.tab();
    expect(onChange).toHaveBeenLastCalledWith({ clis: { codex: other } });
  });
});
