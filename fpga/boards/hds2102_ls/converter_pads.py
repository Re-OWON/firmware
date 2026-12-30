# Pad sites of the ADC and DAC interface; a pad instance has the name of its site. LANES: lane n of
# LvdsCapture (fpga/scope/lvds_capture.py) -> (pin, pad site): 0 to 7 = bits 0 to 7 of group A,
# 8 to 15 = those of group B.
LANES = tuple(("lane_%s%d" % ("ab"[n // 8], n % 8), "pad_iol4_r_x40y%d_%d" % site) for n, site in enumerate((
    (2, 0), (11, 2), (17, 2), (14, 2), (20, 0), (23, 0), (35, 2), (29, 0),
    (32, 2), (44, 2), (47, 2), (53, 2), (53, 0), (59, 0), (65, 2), (71, 2))))
# clock-forwarding pads: pin -> pad site
CLOCK_PADS = {"adc_clk0": "pad_iol4_r_x40y41_2", "adc_clk1": "pad_iol4_r_x40y50_2", "dac_clk": "pad_iol4_b_x20y0_1"}
