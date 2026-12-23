import { StrictMode } from "react";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { App } from "./App";
import { askingDetail, diff, jobDetail, planDetail, scoreboard, state } from "./sample";

function server() {
  let offline = false;
  let status = 200;
  const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    if (offline) throw new TypeError("offline");
    if (status !== 200) return new Response(JSON.stringify({ error: "expired" }), { status });
    const path = String(input);
    let value: unknown;
    if (init?.method === "POST") value = {};
    else if (path === "/api/state") value = state;
    else if (path === "/api/jobs/bbbb") value = askingDetail;
    else if (path === "/api/jobs/cccc") value = jobDetail;
    else if (path === "/api/jobs/cccc/diff") value = { diff, truncated: false };
    else if (path === "/api/plans/p-demo") value = planDetail;
    else if (path === "/api/scoreboard") value = scoreboard;
    else return new Response(JSON.stringify({ error: "not found" }), { status: 404 });
    return new Response(JSON.stringify(value), { status: 200, headers: { "Content-Type": "application/json" } });
  });
  return { fetcher: fetcher as typeof fetch, calls: fetcher, setOffline: (v: boolean) => { offline = v; }, setStatus: (v: number) => { status = v; } };
}

beforeEach(() => {
  sessionStorage.clear();
  history.replaceState(null, "", "/");
  document.title = "orkestr8R";
});

describe("war room", () => {
  test("explains when there is no token", () => {
    const api = server();
    render(<App fetcher={api.fetcher} />);
    expect(screen.getByRole("heading", { name: "orkestr8R" })).toBeInTheDocument();
    expect(screen.getByText("Open the link that ork serve printed. It has the key to this page in it.")).toBeInTheDocument();
    expect(api.calls).not.toHaveBeenCalled();
  });

  test("takes the token once in StrictMode and sends it on requests", async () => {
    history.replaceState(null, "", "/#token=secret");
    const api = server();
    render(<StrictMode><App fetcher={api.fetcher} /></StrictMode>);
    expect(await screen.findByRole("button", { name: "A question about: Rename the settings file" })).toBeInTheDocument();
    expect(location.hash).toBe("");
    expect(sessionStorage.getItem("ork-token")).toBe("secret");
    await userEvent.click(screen.getByRole("tab", { name: "Models" }));
    await screen.findByRole("button", { name: /Show kinds for muse-agents/ });
    expect(api.calls.mock.calls.length).toBeGreaterThan(1);
    for (const [, init] of api.calls.mock.calls) expect(init?.headers).toMatchObject({ Authorization: "Bearer secret" });
  });

  test("lists jobs, opens an asking job, posts its answer and reloads", async () => {
    sessionStorage.setItem("ork-token", "secret");
    const api = server();
    const user = userEvent.setup();
    render(<App fetcher={api.fetcher} />);
    expect(await screen.findByRole("button", { name: "A question about: Rename the settings file" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /parser.*Add a CSV parser/ })).toBeInTheDocument();
    expect(screen.getByText("Pick something on the left to see it.")).toBeInTheDocument();
    await waitFor(() => expect(document.title).toBe("(3) orkestr8R · orkestr8R"));
    await user.click(screen.getByRole("button", { name: "A question about: Rename the settings file" }));
    expect(await screen.findByText("Should the old name still be read?")).toBeInTheDocument();
    await user.type(screen.getByRole("textbox", { name: "Your answer" }), "Yes, keep it");
    const stateBefore = api.calls.mock.calls.filter(([path]) => path === "/api/state").length;
    const jobBefore = api.calls.mock.calls.filter(([path]) => path === "/api/jobs/bbbb").length;
    await user.click(screen.getByRole("button", { name: "Answer" }));
    await waitFor(() => expect(api.calls.mock.calls.some(([path, init]) => path === "/api/jobs/bbbb/answer" && init?.body === JSON.stringify({ answer: "Yes, keep it" }))).toBe(true));
    await waitFor(() => expect(api.calls.mock.calls.filter(([path]) => path === "/api/state").length).toBeGreaterThan(stateBefore));
    await waitFor(() => expect(api.calls.mock.calls.filter(([path]) => path === "/api/jobs/bbbb").length).toBeGreaterThan(jobBefore));
    act(() => window.dispatchEvent(new PopStateEvent("popstate")));
    expect(screen.queryByText("Should the old name still be read?")).not.toBeInTheDocument();
  });

  test("shows the overview's headline and opens a plan from it", async () => {
    sessionStorage.setItem("ork-token", "secret");
    render(<App fetcher={server().fetcher} />);
    expect(await screen.findByRole("heading", { name: "3 things need you." })).toBeInTheDocument();
    const overview = screen.getByRole("region", { name: "What's going on" });
    await userEvent.click(within(overview).getByRole("button", { name: /csv-import/ }));
    expect(await screen.findByRole("heading", { name: "csv-import" })).toBeInTheDocument();
  });

  test("opens a plan and picks an order", async () => {
    sessionStorage.setItem("ork-token", "secret");
    render(<App fetcher={server().fetcher} />);
    await userEvent.click(await screen.findByRole("button", { name: "csv-import needs you: 1 of 3 pieces done" }));
    const graphNode = await screen.findByRole("button", { name: /parser, working/ });
    await userEvent.click(graphNode);
    expect(graphNode).toHaveAttribute("aria-pressed", "true");
    expect(within(screen.getByRole("article", { name: "order parser" })).getByText("Add a CSV parser")).toBeInTheDocument();
  });

  test("posts a plan move and reloads the plan and state", async () => {
    sessionStorage.setItem("ork-token", "secret");
    const api = server();
    const user = userEvent.setup();
    render(<App fetcher={api.fetcher} />);
    await user.click(await screen.findByRole("button", { name: "csv-import needs you: 1 of 3 pieces done" }));
    await user.click(await screen.findByRole("button", { name: /import, stuck/ }));
    await user.type(screen.getByRole("textbox", { name: "What to do differently" }), "Keep both changes");
    const stateBefore = api.calls.mock.calls.filter(([path]) => path === "/api/state").length;
    const planBefore = api.calls.mock.calls.filter(([path]) => path === "/api/plans/p-demo").length;
    await user.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(api.calls.mock.calls.some(([path, init]) => path === "/api/plans/p-demo/retry" && init?.body === JSON.stringify({ order: "import", context: "Keep both changes" }))).toBe(true));
    await waitFor(() => expect(api.calls.mock.calls.filter(([path]) => path === "/api/state").length).toBeGreaterThan(stateBefore));
    await waitFor(() => expect(api.calls.mock.calls.filter(([path]) => path === "/api/plans/p-demo").length).toBeGreaterThan(planBefore));
  });

  test("browser back closes an open job", async () => {
    sessionStorage.setItem("ork-token", "secret");
    render(<App fetcher={server().fetcher} />);
    await userEvent.click(await screen.findByRole("button", { name: "A question about: Rename the settings file" }));
    await screen.findByText("Should the old name still be read?");
    act(() => history.back());
    await waitFor(() => expect(screen.queryByText("Should the old name still be read?")).not.toBeInTheDocument());
    expect(screen.getByText("Pick something on the left to see it.")).toBeInTheDocument();
  });

  test("loads and reloads a diff", async () => {
    sessionStorage.setItem("ork-token", "secret");
    const api = server();
    render(<App fetcher={api.fetcher} />);
    await userEvent.click(await screen.findByRole("button", { name: "Ready to apply: Write the docs for ork serve" }));
    await userEvent.click(await screen.findByRole("button", { name: "Show the diff" }));
    expect(await screen.findByText("new line")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Reload" }));
    await waitFor(() => expect(api.calls.mock.calls.filter(([path]) => path === "/api/jobs/cccc/diff")).toHaveLength(2));
  });

  test("models opens the scoreboard", async () => {
    sessionStorage.setItem("ork-token", "secret");
    const api = server();
    render(<App fetcher={api.fetcher} />);
    await screen.findByRole("button", { name: "A question about: Rename the settings file" });
    expect(api.calls.mock.calls.some(([path]) => path === "/api/scoreboard")).toBe(false);
    await userEvent.click(screen.getByRole("tab", { name: "Models" }));
    expect(await screen.findByRole("button", { name: /Show kinds for muse-agents/ })).toBeInTheDocument();
  });

  test("explains a 401", async () => {
    sessionStorage.setItem("ork-token", "old");
    const api = server();
    api.setStatus(401);
    render(<App fetcher={api.fetcher} />);
    expect(await screen.findByText("This link is from an earlier ork serve. Open the one it printed now.")).toBeInTheDocument();
  });

  test("keeps the last state when the server goes away and recovers", async () => {
    sessionStorage.setItem("ork-token", "secret");
    const api = server();
    render(<App fetcher={api.fetcher} />);
    await screen.findByRole("button", { name: "A question about: Rename the settings file" });
    api.setOffline(true);
    expect(await screen.findByRole("status", {}, { timeout: 3000 })).toHaveTextContent("ork serve isn't answering. Trying again…");
    expect(screen.getByRole("button", { name: "A question about: Rename the settings file" })).toBeInTheDocument();
    api.setOffline(false);
    await waitFor(() => expect(screen.queryByRole("status")).not.toBeInTheDocument(), { timeout: 3000 });
    expect(screen.getByRole("button", { name: "A question about: Rename the settings file" })).toBeInTheDocument();
  });
});
