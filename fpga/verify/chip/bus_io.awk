# Judges the MCU bus pad paths of a routed design: input = prjeagle.sta.analyze --io '^exmc_'
# (flow_seed.sh), slowest path per pad in ns, clock arrival included. Budget: docs/41-facade.md, Bus timing.
# Last line BUS_IO PASS|FAIL.
#   address  pad -> register, path + setup: the address is stable 25 ns before NOE falls and is sampled 8 ns or more after
#            it; 8 ns of the 33 ns stay for the skew between the MCU pins
#   data     register or pad -> data pad: d_out is loaded at most 48 ns after NOE reached its register, the MCU takes the
#            data 100 ns after NOE fell; 25 ns stay for its data setup. The data sheet (GD32F303xB Rev 1.1, table 4-40)
#            asks for 32.2 ns before NOE rises; NOE rises 117 ns after its fall, so data at 84.5 ns would still do
BEGIN { ADDRESS_MAX = 25; DATA_MAX = 75; DOUT_LOADED = 48 }
$2 == "IN" && $3 ~ /^exmc_(a|n)/ {
  for (i = 5; i < NF; i++) { if ($i == "arrival" && path == "") path = $(i + 1); if ($i == "setup") setup = $(i + 1) }
  t = path + setup; path = ""
  if ($3 ~ /^exmc_a/) { seen_address[$3] = 1; if (t > address) address = t }
  if ($3 ~ /^exmc_n(oe|e0)$/ && t > strobe) strobe = t
}
$2 == "OUT" && $3 ~ /^exmc_d/ {
  for (i = 5; i < NF; i++) if ($i == "arrival") t = $(i + 1) + 0
  if ($4 == "ts") { if (t > enable) enable = t }
  else if ($6 !~ /^exmc_/) { seen_data[$3] = 1; if (t > data) data = t }
  else if (t > direct) direct = t
}
/ VOID/ { print; void = 1 }
END {
  read = DOUT_LOADED + strobe + data; if (enable > read) read = enable; if (direct > read) read = direct
  ok = length(seen_address) == 8 && length(seen_data) == 16 && strobe > 0 && enable > 0 && !void && address <= ADDRESS_MAX && read <= DATA_MAX
  printf "BUS_IO %s address %.1f ns (max %d, %d pads), read data %.1f ns after NOE fell (max %d; strobe %.1f, clock to pad %.1f, output enable %.1f, pad to pad %.1f; %d pads)\n", \
    ok ? "PASS" : "FAIL", address, ADDRESS_MAX, length(seen_address), read, DATA_MAX, strobe, data, enable, direct, length(seen_data)
}
