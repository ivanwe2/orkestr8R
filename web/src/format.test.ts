import { ago, duration, money, percent, plural, shortModel, speed, tokens } from "./format";

test("money: four decimals under a cent, else two", () => {
  expect(money(0.0033)).toBe("$0.0033");
  expect(money(1.234)).toBe("$1.23");
  expect(money(0)).toBe("$0.0000");
  expect(money(null)).toBe("-");
});

test("tokens: whole, k, M", () => {
  expect(tokens(950)).toBe("950");
  expect(tokens(12_000)).toBe("12k");
  expect(tokens(1_200_000)).toBe("1.2M");
  expect(tokens(null)).toBe("-");
});

test("duration: seconds, minutes, hours", () => {
  expect(duration(45)).toBe("45s");
  expect(duration(200)).toBe("3m 20s");
  expect(duration(3900)).toBe("1h 05m");
  expect(duration(null)).toBe("-");
});

test("percent: a share as a whole percent", () => {
  expect(percent(0.94)).toBe("94%");
  expect(percent(1)).toBe("100%");
  expect(percent(null)).toBe("-");
});

test("speed: one decimal under 100, whole from 100 up", () => {
  expect(speed(61.5)).toBe("61.5 t/s");
  expect(speed(100)).toBe("100 t/s");
  expect(speed(123.4)).toBe("123 t/s");
  expect(speed(null)).toBe("-");
});

test("shortModel: the part after the last slash", () => {
  expect(shortModel("deepseek/deepseek-v4.1-flash-1214")).toBe("deepseek-v4.1-flash-1214");
  expect(shortModel("muse-agents")).toBe("muse-agents");
  expect(shortModel(null)).toBe("-");
});

test("ago: just now, minutes, hours, days", () => {
  const now = "2026-12-22T10:01:35Z";
  expect(ago("2026-12-22T10:01:00Z", now)).toBe("just now");
  expect(ago("2026-12-22T09:56:35Z", now)).toBe("5m ago");
  expect(ago("2026-12-22T07:01:35Z", now)).toBe("3h ago");
  expect(ago("2026-12-20T10:01:35Z", now)).toBe("2d ago");
});

test("plural: one and many", () => {
  expect(plural(1, "job")).toBe("1 job");
  expect(plural(2, "job")).toBe("2 jobs");
  expect(plural(0, "job")).toBe("0 jobs");
  expect(plural(2, "checks", "checks")).toBe("2 checks");
});
