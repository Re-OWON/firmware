"use strict";
/* The start of the loader from the web page: which program is on a chosen port, whether a chosen loader file is the one of the page, and
   rl_start.js run over a Web Serial port. Loaded after rl_wire.js, rl_session.js and rl_start.js, before rl_page_port.js and rl_page_state.js. */
const RLPageStart = ((wire, starter, stock, stream, StockTransport) => {
const {USB, Failure, reasonOf, parsePin, sha256Hex} = wire;
const {START, STARTERS, checked, connectLoader, reachLoader, start} = starter;
const {STOCK_PRODUCT, identifyStock} = stock;

const WRONG_LOADER_FILE = "The loader in this file is not the one of this page: take the page and the file of the same release.";

// What the browser offers at Connect: the loader, the two programs that start it, and a scope on the original firmware.
const SERIAL_FILTERS = [{usbVendorId: USB.vendor, usbProductId: USB.product},
  ...Object.values(STARTERS).map(({usb}) => ({usbVendorId: usb.vendor, usbProductId: usb.product})),
  {usbVendorId: USB.vendor, usbProductId: STOCK_PRODUCT}];

// The program on a port of the browser: "original" (a scope on the original firmware), "app" or "rescue" (the keys of STARTERS), or "loader".
function programOn(port) {
  const {usbProductId} = port.getInfo();
  if (usbProductId === STOCK_PRODUCT) return "original";
  const found = Object.entries(STARTERS).find(([, {usb}]) => usb.product === usbProductId);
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

// The original firmware stopped taking the loader stream part way (a Failure the page shows): its "what to do" differs, so the page tells it apart.
class StreamStopped extends Failure {}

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

/* Sends `image` to a scope on the original firmware on the open `port` (a WebSerialPort opened by openStock, its reader and writer not taken)
   and starts it through stock_stream.js: *IDN? is checked first, so only V8.8.2 gets the stream. True/false/Failure as startLoader; the P4
   sentence for a stream that stops differs from the tool's. `onLine(sent, total)` hears the stream's progress, `onWait()` the port wait. */
async function startLoaderStock(port, image, {onLine, onWait}) {
  checked(image);                                               // a bad loader image is refused before anything is sent
  const transport = StockTransport(port.port, port.clock);
  await identifyStock(transport);
  try {
    await stream.launch(transport, image, {progress: (sent, total) => onLine(sent, total)});
  } catch (err) {
    throw new StreamStopped(`The scope stopped taking the loader stream (${reasonOf(err)}).`);
  }
  const loader = {
    release: () => port.close(),
    find: () => { onWait(); return listedLoader(port); },
    connect: () => connectLoader(port, port.transport),
  };
  try { await reachLoader({clock: port, say() {}, loader}); } catch (err) {
    if (err instanceof NeedsClick) return false;
    throw err;
  }
  return true;
}

return {WRONG_LOADER_FILE, StreamStopped, SERIAL_FILTERS, programOn, loaderPorts, loaderFileFault, startLoader, startLoaderStock};
})(typeof module === "object" ? require("./rl_wire.js") : RLWire, typeof module === "object" ? require("./rl_start.js") : RLStart,
  typeof module === "object" ? require("./rl_stock.js") : RLStock,
  typeof module === "object" ? require("../ramlaunch/stock_stream.js") : ReowonStockStream,
  typeof module === "object" ? require("../ramlaunch/stock_web_transport.js") : StockWebTransport);
if (typeof module === "object") module.exports = RLPageStart;
