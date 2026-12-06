"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const { Stack } = require("../src/stack.js");

test("peek on an empty stack is undefined", () => {
    const stack = new Stack();
    assert.equal(stack.peek(), undefined);
});

test("peek doesn't remove the top item", () => {
    const stack = new Stack();
    stack.push("a");
    stack.push("b");
    assert.equal(stack.peek(), "b");
    assert.equal(stack.size, 2);
    assert.equal(stack.pop(), "b");
    assert.equal(stack.size, 1);
});

test("size counts what is left after pushes and pops", () => {
    const stack = new Stack();
    stack.push(1);
    stack.push(2);
    stack.push(3);
    stack.pop();
    assert.equal(stack.size, 2);
});

test("size is a getter, not a function", () => {
    const stack = new Stack();
    assert.equal(typeof stack.size, "number");
    assert.notEqual(typeof stack.size, "function");
});