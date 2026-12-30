# Judges the MCU bus pad paths of a routed design: input = prjeagle.sta.analyze --io '^exmc_'
# (flow_seed.sh), slowest path per pad in ns, clock arrival included. Budget: docs/developer/41-facade.md,
# Bus timing; the data sheet side of it: flow/README.md. Last line BUS_IO PASS|FAIL.
#   address  pad -> register, path + setup: the address is stable 25 ns before NOE falls and is
#            sampled 8 ns or more after it; 8 ns of the 33 ns stay for the skew between the MCU pins
#   data     register or pad -> data pad: d_out is loaded at most 48 ns after NOE reached its
#            register, the MCU takes the data 100 ns after NOE fell; 25 ns stay for its data setup
#   write    data pad -> register of the core (the clock that samples NOE), path + setup: sampled 32 ns or
#            more after NWE fell. The MCU puts the data out at about that fall and its documents name no
#            largest delay, so half of the 32 ns is left for it
#   reload   data, address, NE0 pad -> the two registers clocked by NWE, path + setup: the pins stand 41.7 ns
#            before NWE rises (clock_params.py); half is left for the MCU, as in nwe_hold.py. The delay of
#            NWE to its registers helps and is not counted
# image=restore: the rows of that image answer without a clock. No NOE or data register exists there, so
#   every data pad needs its output enable path, and the slowest pad to pad path is judged as the read
BEGIN { ADDRESS_MAX = 25; DATA_MAX = 75; DOUT_LOADED = 48; WRITE_MAX = 16; RELOAD_MAX = 20 }
$2 == "IN" && $3 ~ /^exmc_(a|d|n)/ {
  clock = ""
  for (i = 5; i < NF; i++) {
    if ($i == "arrival" && path == "") path = $(i + 1)
    if ($i == "setup") setup = $(i + 1)
    if ($i == "clk") clock = $(i + 1)
  }
  t = path + setup; path = ""
  if (t > slowest[clock, $3]) slowest[clock, $3] = t
  if ($3 == "exmc_noe") core = clock
  if ($3 ~ /^exmc_a/) { seen_address[$3] = 1; if (t > address) address = t }
  if ($3 ~ /^exmc_n(oe|e0)$/ && t > strobe) strobe = t
}
$2 == "OUT" && $3 ~ /^exmc_d/ {
  for (i = 5; i < NF; i++) if ($i == "arrival") t = $(i + 1) + 0
  if ($4 == "ts") { seen_enable[$3] = 1; if (t > enable) enable = t }
  else if ($6 !~ /^exmc_/) { seen_data[$3] = 1; if (t > data) data = t }
  else if (t > direct) direct = t
}
/ VOID/ { print; void = 1 }
END {
  read = DOUT_LOADED + strobe + data; if (enable > read) read = enable; if (direct > read) read = direct
  if (image == "restore") {
    print "BUS_IO check not asked of the restore image: strobe and data registers (reads take no clock)"
    read = enable > direct ? enable : direct; reads_ok = length(seen_enable) == 16 && direct > 0
  } else reads_ok = length(seen_data) == 16 && strobe > 0
  for (key in slowest) {
    split(key, part, SUBSEP)
    if (part[1] != core) { if (part[2] ~ /^exmc_d/) reload_pads++; if (slowest[key] > reload) reload = slowest[key] }
    else if (part[2] ~ /^exmc_d/) { write_pads++; if (slowest[key] > write) write = slowest[key] }
  }
  write_ok = image == "restore" || write_pads == 16 && write <= WRITE_MAX
  reload_ok = reload_pads == 16 && reload <= RELOAD_MAX
  if (image != "restore") printf "BUS_IO_WRITE %s data %.3f ns (max %d, %d pads)\n", write_ok ? "ok" : "FAIL", write, WRITE_MAX, write_pads
  printf "BUS_IO_RELOAD %s setup at the registers on NWE %.3f ns (max %d, %d data pads)\n", reload_ok ? "ok" : "FAIL", reload, RELOAD_MAX, reload_pads
  ok = length(seen_address) == 8 && reads_ok && enable > 0 && !void && address <= ADDRESS_MAX && read <= DATA_MAX && write_ok && reload_ok
  printf "BUS_IO %s address %.1f ns (max %d, %d pads), read data %.1f ns after NOE fell (max %d; strobe %.1f, clock to pad %.1f, output enable %.1f, pad to pad %.1f; %d pads)\n", \
    ok ? "PASS" : "FAIL", address, ADDRESS_MAX, length(seen_address), read, DATA_MAX, strobe, data, enable, direct, length(seen_data)
}
