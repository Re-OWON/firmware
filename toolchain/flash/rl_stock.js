"use strict";
/* The one home for what tells a scope on the original firmware V8.8.2 apart: its USB product id, the *IDN? answer and the time it is given,
   and the identify step that both the command line tool (rl_start_node.mjs) and the web page (rl_page_start.js) run before any loader byte.
   A browser global (RLStock) and a CommonJS module; loaded after rl_wire.js. */
const RLStock = ((wire) => {
const {Failure} = wire;

const STOCK_PRODUCT = 0x1234;     // the USB product id of a scope on the original firmware (docs/50-stock-ram-launch.md)
const STOCK_IDN_MS = 1500;        // a reply to *IDN? is expected within this (docs/50-stock-ram-launch.md)
const STOCK_IDN = /^OWON,HDS307S,[^,]*,V8\.8\.2$/;    // the original firmware's *IDN? answer, a host-visible format (docs/50-stock-ram-launch.md)

// Send *IDN? and check the original firmware V8.8.2 answered, before any packet of the stream; a Failure in one sentence otherwise.
async function identifyStock(transport) {
  await transport.send(new TextEncoder().encode("*IDN?"));
  const reply = new TextDecoder().decode(await transport.receive(STOCK_IDN_MS)).trim();
  if (STOCK_IDN.test(reply)) return;
  throw new Failure(reply
    ? `The scope answered *IDN? with ${JSON.stringify(reply)}, which is not the original firmware V8.8.2; nothing was sent.`
    : `The scope did not answer *IDN? within ${STOCK_IDN_MS / 1000} s; it may not be the original firmware, and nothing was sent.`);
}

return {STOCK_PRODUCT, STOCK_IDN, STOCK_IDN_MS, identifyStock};
})(typeof module === "object" ? require("./rl_wire.js") : RLWire);
if (typeof module === "object") module.exports = RLStock;
