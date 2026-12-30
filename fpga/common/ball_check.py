# A ball that the board drives must stay an input of the chip: an output there works against the
# chip on the other side and can damage both. Which balls these are is a fact of the board
# (INPUT_BALLS of its pins.py). netlist.py refuses to write a chip with such an output. Standard
# library only.
import csv


def driven_inputs(board):
    """'net (ball)' of every output and bidirectional pin of the chip on a ball that has to be an input"""
    with open(board.pins_csv) as f:
        balls = {row["net"]: row["ball"] for row in csv.DictReader(f)}
    return ["%s (%s)" % (net, balls[net]) for net, direction in board.pins.PINS
            if direction != "i" and balls[net] in board.pins.INPUT_BALLS]
