# Pad sites of the ADC and DAC interface; a pad instance in fpga/scope/pads.py has the name of its site.
# ADC data pads (IDDR on the capture clock) by core input bit: CH1 (`adc.a`, fifo_a) = adc_d8..d15,
# CH2 (`adc.b`, fifo_b) = adc_d7 d6 d5 d4 d3 d2 d0 d1; the instance name is the pad site
ADC_IDDR = {
    0: "pad_iol4_r_x40y11_3", 1: "pad_iol4_r_x40y2_1", 2: "pad_iol4_r_x40y17_3", 3: "pad_iol4_r_x40y11_2",
    4: "pad_iol4_r_x40y17_2", 5: "pad_iol4_r_x40y14_3", 6: "pad_iol4_r_x40y20_1", 7: "pad_iol4_r_x40y23_1",
    8: "pad_iol4_r_x40y32_3", 9: "pad_iol4_r_x40y32_2", 10: "pad_iol4_r_x40y44_3", 11: "pad_iol4_r_x40y44_2",
    12: "pad_iol4_r_x40y47_3", 13: "pad_iol4_r_x40y47_2", 14: "pad_iol4_r_x40y53_3", 15: "pad_iol4_r_x40y53_0",
}
ADC_A = (8, 9, 10, 11, 12, 13, 14, 15)
ADC_B = (7, 6, 5, 4, 3, 2, 0, 1)
# clock-forwarding pads: pin -> pad site
CLOCK_PADS = {"adc_clk0": "pad_iol4_r_x40y35_3", "adc_clk1": "pad_iol4_r_x40y35_1", "dac_clk": "pad_iol4_b_x17y0_2"}
