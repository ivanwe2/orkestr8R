"use strict";

// A last-in, first-out stack of values.
class Stack {
    constructor() {
        this.items = [];
    }

    push(x) {
        this.items.push(x);
    }

    pop() {
        return this.items.pop();
    }
}

module.exports = { Stack };