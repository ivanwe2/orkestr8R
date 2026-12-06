const { getUsr } = require("./users.js");

function report(ids) {
  return ids.map((id) => getUsr(id).name).join(", ");
}

module.exports = { report };