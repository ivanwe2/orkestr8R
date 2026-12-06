const { getUser } = require("./users.js");
const { report } = require("./report.js");

function main() {
  return report([1, 2]) + " / " + getUser(3).name;
}

module.exports = { main };