"use strict";
/* The start of the loader from the web page: which program is on a chosen port, whether a chosen loader file is the one of the page, and
   rl_start.js run over a Web Serial port. Loaded after rl_wire.js, rl_session.js and rl_start.js, before rl_page_state.js. */
const RLPageStart = ((wire, starter) => {
const {USB, Failure, parsePin, sha256Hex} = wire;
const {START, STARTERS, checked, connectLoader, start} = starter;

const WRONG_LOADER_FILE = "This loader file is not the one of this page: take the loader file of the same release.";

// What the browser offers at Connect: the loader and the two programs that start it.
const SERIAL_FILTERS = [{usbVendorId: USB.vendor, usbProductId: USB.product},
  ...Object.values(STARTERS).map(({usb}) => ({usbVendorId: usb.vendor, usbProductId: usb.product}))];

// The program on a port of the browser: "app" or "rescue" (the keys of STARTERS), or "loader".
function programOn(port) {
  const {usbProductId} = port.getInfo(), found = Object.entries(STARTERS).find(([, {usb}]) => usb.product === usbProductId);
  return found ? found[0] : "loader";
}

// The loader ports that the user has allowed and that are plugged in now.
async function loaderPorts(serial) {
  return (await serial.getPorts()).filter((port) => port.getInfo().usbVendorId === USB.vendor && port.getInfo().usbProductId === USB.product);
}

// Why this file cannot be started by a page with the pin line `pin`, as a sentence, or null.
async function loaderFileFault(image, pin) {
  try {
    checked(image);
    parsePin(pin);
  } catch (err) {
    if (err instanceof Failure) return err.message;
    throw err;
  }
  return (await sha256Hex(image)) === JSON.parse(pin).sha256 ? null : WRONG_LOADER_FILE;
}

const LISTED_WITHIN_S = 3, LIST_POLL_S = 0.1;       // the browser lists an allowed port only once the loader is on the USB

// The browser does not list the loader's port: it gives a new port only after a click of the user.
class NeedsClick extends Error {}

// The one loader port that the browser lists, asked for again until LISTED_WITHIN_S after the port of the starter is closed.
async function listedLoader(port) {
  const end = port.now() + LISTED_WITHIN_S;
  for (;;) {
    const ports = await loaderPorts(port.serial);
    if (ports.length === 1) return ports;
    if (port.now() >= end) throw new NeedsClick();
    await port.sleep(LIST_POLL_S);
  }
}

/* Sends `image` to the program `name` ("app" or "rescue") on the open `port` (a WebSerialPort) and starts it. True: the loader's port was
   listed, it is open and has said HELLO. False: it is not listed, the user must choose it. A Failure says why nothing was started.
   `onLine(done, total)` hears every line that is sent, `onWait()` that the port of the loader is waited for. */
async function startLoader(port, name, image, {onLine, onWait}) {
  const total = checked(image).length;
  const transport = {
    receive: (ms) => port.transport.receive(ms),
    send: (bytes) => {
      const line = /^RAMLOADW ([0-9a-f]+) /.exec(new TextDecoder().decode(bytes));
      if (line) onLine(parseInt(line[1], 16) / START.LINE_BYTES + 1, total);
      return port.transport.send(bytes);
    },
  };
  const loader = {
    release: () => port.close(),
    find: () => { onWait(); return listedLoader(port); },
    connect: () => connectLoader(port, port.transport),
  };
  try { await start(image, STARTERS[name], {transport, clock: port, say() {}, loader}); } catch (err) {
    if (err instanceof NeedsClick) return false;
    throw err;
  }
  return true;
}

return {WRONG_LOADER_FILE, SERIAL_FILTERS, programOn, loaderPorts, loaderFileFault, startLoader};
})(typeof module === "object" ? require("./rl_wire.js") : RLWire, typeof module === "object" ? require("./rl_start.js") : RLStart);
if (typeof module === "object") module.exports = RLPageStart;
