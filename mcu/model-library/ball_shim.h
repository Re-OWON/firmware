/* A design at its balls: what a Verilator harness exports for `BallLibrary` (src/balls.rs).
 * One harness per design; the names are the ball names of the package ("K3", "T4", upper case).
 * Of an LVDS pair only the ball named by the caller is set: the harness drives the other leg. */
#ifndef BALL_SHIM_H
#define BALL_SHIM_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Builds the design at time 0. 0 = done, else an error. Called once, first. */
int balls_init(void);
/* The number of a ball for the calls below, -1 = the design has no such ball. */
int ball_find(const char *name);
/* balls_advance stops at each change of this ball from now on. */
void ball_watch(int ball);
/* Drives the ball to 0 or 1 until the next call for it; it acts in the next balls_advance. */
void ball_set(int ball, int level);
/* The outside stops driving the ball (for balls of both directions). */
void ball_release(int ball);
/* The level at the ball now, 0 or 1. */
int ball_get(int ball);
/* Runs the design for at most `ps` picoseconds (`ps` > 0) and stops early right after the first
 * change of a watched ball. Gives the time that passed, 1 to `ps`. */
uint64_t balls_advance(uint64_t ps);
#ifdef __cplusplus
}
#endif
#endif
