"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const { Stack } = require("../src/stack.js");

test("pop gives back what was pushed last", () => {
    const stack = new Stack();
    stack.push(1);
    stack.push(2);
    assert.equal(stack.pop(), 2);
    assert.equal(stack.pop(), 1);
});

test("peek gives the top item without removing it", () => {
    const stack = new Stack();
    stack.push("top");
    assert.equal(stack.peek(), "top");
});