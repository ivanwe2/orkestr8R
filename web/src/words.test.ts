import { held, passed, running } from "./sample";
import { countPieces, findingOutcome, progressText, reasonText, standing, word } from "./words";

describe("word", () => {
  test("a job that passed and a piece that merged read the same", () => {
    expect(word("passed")).toBe("done");
    expect(word("merged")).toBe("done");
  });

  test("whatever stopped short is stuck, and whatever asks needs you", () => {
    for (const status of ["held", "failed_checks", "gave_up", "error"] as const) {
      expect(word(status)).toBe("stuck");
    }
    expect(word("waiting")).toBe("needs you");
  });

  test("a plan that's done is ready: its work isn't on your branch yet", () => {
    expect(word("done")).toBe("ready");
    expect(word("applied")).toBe("applied");
  });
});

describe("standing", () => {
  test("a held piece is stuck though its job passed", () => {
    expect(standing(held, true)).toBe("held");
  });

  test("a passed job of a live plan is being checked until its piece is merged", () => {
    const job = { ...held, note: null };
    expect(standing(job, true)).toBe("merging");
    expect(standing(job, false)).toBe("passed");
    expect(standing({ ...job, note: "merged · recovered 1x" }, true)).toBe("merged");
  });

  test("any other job stands as it says", () => {
    expect(standing(running, true)).toBe("running");
    expect(standing({ ...passed, readonly: true }, false)).toBe("passed");
  });

  test("a job on its own that passed is ready to apply", () => {
    expect(word(standing(passed, false))).toBe("ready");
  });
});

describe("reasonText", () => {
  test("a known reason is a sentence, an unknown one stays, none is none", () => {
    expect(reasonText("max_turns")).toBe("It used up its turns before it was finished.");
    expect(reasonText("no_tool_calls")).toBe("It only wrote text and did nothing.");
    expect(reasonText("the server answered 500")).toBe("the server answered 500");
    expect(reasonText(null)).toBeNull();
    expect(reasonText("")).toBeNull();
  });
});

describe("findingOutcome", () => {
  test("each outcome has its plain words", () => {
    expect(findingOutcome("fixed")).toBe("Fixed, with a test");
    expect(findingOutcome("proving")).toBe("A test for it is being tried.");
    expect(findingOutcome("fixing")).toBe("A test shows it. Being fixed.");
    expect(findingOutcome("not_fixed")).toBe("A test shows it, but the fix didn't work.");
    expect(findingOutcome("unproved")).toBe("Couldn't be proved");
  });

  test("no outcome, or an unknown one, is none", () => {
    expect(findingOutcome(null)).toBeNull();
    expect(findingOutcome("")).toBeNull();
    expect(findingOutcome("something new")).toBeNull();
  });
});

describe("progressText", () => {
  test("says how the pieces stand, without the parts that are zero", () => {
    const counts = countPieces(["merged", "merged", "running", "merging", "held", "waiting", "pending", "ready"]);
    expect(progressText(counts)).toBe(
      "2 of 8 pieces done. 1 working, 1 checking, 1 needs you, 1 stuck, 2 waiting.",
    );
    expect(progressText(countPieces(["merged", "running"]))).toBe("1 of 2 pieces done. 1 working.");
  });

  test("all done, and a dropped piece doesn't count", () => {
    expect(progressText(countPieces(["merged", "merged", "dropped"]))).toBe("All 2 pieces are done.");
    expect(progressText(countPieces(["merged"]))).toBe("The one piece is done.");
  });
});
