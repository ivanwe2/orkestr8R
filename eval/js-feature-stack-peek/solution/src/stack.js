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

    // The top item, without removing it; undefined when the stack is empty.
    peek() {
        return this.items[this.items.length - 1];
    }

    // How many items are on the stack.
    get size() {
        return this.items.length;
    }
}

module.exports = { Stack };