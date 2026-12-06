const test = require("node:test");
const assert = require("node:assert");

const { report } = require("../src/report.js");
const { main } = require("../src/index.js");

test("report joins the names of the ids", () => {
  assert.strictEqual(report([1, 2]), "user1, user2");
});

test("main puts the report and one more name together", () => {
  assert.strictEqual(main(), "user1, user2 / user3");
});