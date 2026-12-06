const { getUser } = require("./users.js");

function report(ids) {
  return ids.map((id) => getUser(id).name).join(", ");
}

module.exports = { report };