// @vitest-environment jsdom
import "../../../test/setup-dom.js";
import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const freshnessRuns = vi.hoisted(() => vi.fn());
vi.mock("../../api", () => ({ api: { freshnessRuns } }));

import RunsTable from "./RunsTable";

let hiddenNow = false;
const setHidden = (value: boolean) => {
  hiddenNow = value;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hiddenNow });
  document.dispatchEvent(new Event("visibilitychange"));
};

const makeRun = (status: "running" | "succeeded") => ({
  id: "run-1",
  policy_id: "pol-1",
  status,
  created_at: "2026-12-24T00:00:00Z",
  updated_at: "2026-12-24T00:00:01Z",
  stats: { succeeded: status === "succeeded" ? 1 : 0, failed: 0, total: 1 },
  items: [],
});

beforeEach(() => {
  vi.useFakeTimers();
  freshnessRuns.mockReset();
  setHidden(false);
});

afterEach(() => {
  vi.useRealTimers();
});

describe("RunsTable polling lifecycle", () => {
  it("pauses polling while hidden, catches up on foreground, and skips terminal runs", async () => {
    freshnessRuns.mockResolvedValue({ items: [makeRun("running")] });
    const view = render(<RunsTable env="prod" canManage={false} />);
    await act(async () => { await Promise.resolve(); });
    expect(freshnessRuns).toHaveBeenCalledTimes(1);

    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(freshnessRuns).toHaveBeenCalledTimes(2);

    act(() => setHidden(true));
    await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
    expect(freshnessRuns).toHaveBeenCalledTimes(2);

    freshnessRuns.mockResolvedValue({ items: [makeRun("succeeded")] });
    await act(async () => {
      setHidden(false);
      await Promise.resolve();
    });
    expect(freshnessRuns).toHaveBeenCalledTimes(3);

    // Terminal status disables further polling.
    await act(async () => { await vi.advanceTimersByTimeAsync(15000); });
    expect(freshnessRuns).toHaveBeenCalledTimes(3);
    view.unmount();
  });
});
