const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");

const users = require("../src/users.js");
const { report } = require("../src/report.js");
const { main } = require("../src/index.js");

test("getUser gives the same user as getUsr did", () => {
  assert.strictEqual(users.getUser(7).name, "user7");
});

test("getUsr is no longer exported", () => {
  assert.strictEqual(users.getUsr, undefined);
});

test("no source file still mentions getUsr", () => {
  for (const name of ["users.js", "report.js", "index.js"]) {
    const text = fs.readFileSync(path.join(__dirname, "..", "src", name), "utf8");
    assert.ok(!text.includes("getUsr"), `${name} still contains getUsr`);
  }
});

test("report still gives the same results", () => {
  assert.strictEqual(report([1, 2]), "user1, user2");
});

test("main still gives the same result", () => {
  assert.strictEqual(main(), "user1, user2 / user3");
});