"""Main-loop part of hot_calls.py (which runs it): every function that a main-loop pass reaches.

pass_check walks an ELF (hot_calls.Elf) from the functions that main_pass calls and FAILs on a
function that neither PASS_EVENT nor PASS_SLOW names and that lies behind the fast block of
mcu/fw/memory.x: such code is fast only as long as the block is short enough for it.
pass_selftest: hot_calls.py --selftest.
"""
import re

from hot_calls import SLOW, Elf, find_roots, place, pointer_edges, reach

# The main loop. main_pass is inlined into main, whose direct callees are then the roots: every pass
# function, and the start-up code before the loop.
PASS_ROOTS = (r'^hds307s_fw::main_pass$',)
PASS_INLINED = {PASS_ROOTS[0]: r'^hds307s_fw::__cortex_m_rt_main$'}
# Functions the pass walk does not enter and accepts in slow flash, each with the event it runs on.
# Not ALLOW: that list is for the drawing code, where a name such as fpgamap::gen means a screen
# that is not shown; here it would hide a call of every pass. Patterns start with ^: a type argument
# in the name of another function must not match.
PASS_EVENT = {
    r'^core::(panicking|slice::index|panic|cell::panic_already)': 'panic path',
    r'^core::(option|result)::(unwrap|expect)_failed': 'panic path',
    r'^rust_begin_unwind': 'panic path',
    r'^<core::ops::range::\w+<usize> as core::slice::index::SliceIndex<\[u8\]>>::index':
        'USB reply bytes, only while a reply is sent',
    r'^hds307s_fw::pass::screen::(pass_draw|hot::draw_screen)$': 'checked by the walk from ROOTS',
    r'^ui::screen::draw$': 'checked by the walk from ROOTS',
    r'^OUTLINED_FUNCTION_': 'a few instructions, placed by link_cold.py from who refers to them',
    # start-up, before the loop
    r'^hds307s_fw::(pass::boot::|(pass::acq::)?image_loaded_start$|drive::recover|handover::quiesce$)': 'start-up',
    r'^hds307s_fw::pass::image::(load_image|image_features|boot_ready_wait|cold::(start_image|send_display_setup)$)': 'start-up',
    r'^hds307s_fw::pass::selfcal::boot_notes': 'start-up',
    r'^settings::(fixed_file::open|store::Store>::)': 'start-up, a settings save',
    r'^<settings::store::Store>::(scan|read_valid)': 'start-up, a settings save',
    r'^<?fat::|^<hds307s_fw::drive::Drive as fat::Disk>': 'the file system: start-up, file work',
    r'^<?hds307s_fw::pass::fpga_update::': 'an update of the FPGA image',
    r'^<scope_core::fe::Cal>::parse_master': 'start-up',
    r'^<files::(calib::CalibIo|refs::RefIo)>::open': 'start-up',
    r'^files::logger::cold::recover': 'start-up',
    # keys, menu, files, commands
    r'^<app::command::App>::(apply|start|start_shown|restart_with|run_stop_shown|gen_put)::':
        'a command, a failed frame that stops Hold = Mask, an image load',
    r'^<hds307s_fw::pass::state::FileState>::flush_now': 'a power-off, a due reset',
    r'^hds307s_fw::pass::files::cold::log_end$': 'a power-off that ended a log',
    r'^hds307s_fw::pass::acq::cold::tasks_arm(::<|$)':
        'the passes of up to 400 ms after a start that changed an input setting (Acquire::is_settling)',
    r'^hds307s_fw::pass::acq::cold::loop_hold_edge$':
        'the DMM or GEN page opens or closes, Self-cal starts or ends',
    r'^hds307s_fw::pass::acq::cold::tasks_(reboot|store_phase)$':
        'a due reset, a finished phase scan',
    r'^hds307s_fw::pass::keys::cold::(keys_press_run|menu_act_run)$': 'a key press, a menu action',
    r'^hds307s_fw::pass::usb_io::cold::screen_start::': 'a CHn? query starts its wait',
    r'^<hds307s_fw::settings_io::Saver>::note': 'a changed setting or stored content',
    r'^<files::refs::RefIo>::menu_closed': 'the menu closed after its time',
    r'^<ui::note::Note>::put': 'a new note',
    # timers of 100 ms and more
    r'^hds307s_fw::pass::image::lock_poll': 'a poll of 500 ms',
    r'^<drivers::adc::BatteryAdc>::read': 'a poll of 2 s',
    r'^<app::timers::Limits>::chosen': 'a poll of 2 s, a SCPI message that changed something',
    r'^hds307s_fw::pass::timers::upgrade_state': 'a poll of 2 s',
    r'^<app::command::App>::runs_measure_math': 'measure tick (100 ms), start of a take run',
    r'^<scope_core::measure::Update>::(longest_period_ps|run_mean_is_of_the_record|judge_alias)':
        'measure tick (100 ms)',
    r'^scope_core::measure::cold::': 'measure tick (100 ms)',
    r'^<scope_core::measure::cold::': 'measure tick (100 ms)',
    r'^<fpgamap::acquire::Acquire>::(see_heights$|follow_trig::<)': 'measure tick (100 ms)',
    r'^<app::command::App>::autoset_stats::': 'measure tick (100 ms) while autoset runs',
    r'^<app::command::App>::bode_tick_cold::':
        'measure tick (100 ms) of a Bode sweep or of a plot to release',
    # USB transfers
    r'^<(scpi::|tmc::|hds307s_fw::tmc::ResponseOut)': 'a SCPI message',
    r'^<core::cell::lazy::LazyCell<app::scpi_tree::': 'a SCPI message',
    r'^<dmm::session::Session>::remote_copy': 'a SCPI message',
    r'^<usb_disk::Disk>::prevent_allow': 'a PREVENT ALLOW command of the PC',
    r'^usbmsc::subclass::is_class_request': 'a USB control request',
    # take run and decode: once per run or per read of a run
    r'^hds307s_fw::pass::take_run::hot::loop_start': 'start of a take run',
    r'^fpgamap::take_run::done::': 'end of a take run',
    r'^fpgamap::take_run::pops::cold::': 'start of a measure read',
    r'^fpgamap::take_run::debug_reads::': 'the FFT read of a raw console run',
    r'^<scope_core::(tone::Acc>::finish|meas_stream::(long_highs::LongHighs>::judge_edges|'
    r'PairEdges>::missed))': 'end of a measure read',
    r'^<scope_core::decode::(dali::Dali|ws2812::Ws2812|modbus::Modbus)>::finish':
        'end of a decode read',
    r'^<scope_core::decode::job::(Decoder>::new|DecodeJob>::decoder$)': 'start of a decode read',
    r'^<scope_core::decode::job::DecodeJob>::(end|stop)_find$|^hds307s_fw::pass::acq::cold::tasks_baud_found$':
        'end of a search for the baud rate',
    r'^scope_core::trig_align::cold::': 'the display read of a run with ETS',
    r'^<scope_core::trig_align::HeldTrace>::(known_)?skip$': 'a picture of a stopped record',
    # generator, DMM
    r'^<dmm::(session::Session>::goal_step|Plan>::(key|push)|Reading>::overload)':
        'a meter frame, a plan of the meter',
    r'^dmm::(plan_to|mode_plan|stats::)': 'a meter frame, a plan of the meter',
}
# Slow functions that run in every pass, or in every pass while a mode, a transfer or a task lasts:
# known, candidates for the fast flash. An entry leaves the list with the move: one that matches no
# slow function is a FAIL.
PASS_SLOW = {
    r'^hds307s_fw::console_cmd::console_dispatch$': 'returns when no byte waits',
    r'^hds307s_fw::pass::scpi_link::scpi_after$': 'returns when no change waits',
    r'^<fpgamap::screen_wait::ScreenWait>::abort::': 'while no query is suspended',
    r'^hds307s_fw::drive::cold::table_guard_session$': 'three tests of the disk state',
    r'^<app::readout_view::CounterHold>::track$': 'while the scope screen has a setup',
    r'^<scope_core::decode::job::DecodeJob>::(page|set_page)$': 'the page of the event list',
    r'^<dmm::Plan>::steps$': 'DmmLink::busy, twice per pass',
    r'^ui::dmm_screen::view$': 'twice per pass on the DMM screen',
    # while a mode, a transfer or a task lasts
    r'^hds307s_fw::pass::files::cold::files_body$':
        'while a log, a file task or a table upload runs, a settings save or a mask band waits',
    r'^hds307s_fw::pass::acq::cold::tasks_steps$': 'while Self-cal or autoset runs',
    r'^hds307s_fw::pass::keys::cold::trigger_centre_pending$': 'while Trigger Center waits',
    r'^hds307s_fw::pass::usb_io::cold::usb_resume_read$': 'while a query is suspended',
    r'^hds307s_fw::console_cmd::ram_loader::take_pass$':
        'while the RAM loader takes its image; no other pass function runs then',
    r'^<usb_disk::Disk>::write_phase::': 'while a WRITE of the PC runs',
    r'^<drivers::nor::Nor<.*>::(command_with_address|transfer)$':
        'while a READ of the PC runs: per block',
    r'^<scope_core::meas_stream::Fit>::rel_wide$':
        'while a measure read runs: per edge of 512 samples and more',
    r'^<scope_core::decode::job::Decoder>::feed_cold$':
        'while a read of Modbus, WS2812 or DALI runs: per piece of samples',
    r'^<scope_core::decode::job::key::Key>::listing_part$':
        'while a record is held with the event list on',
    r'^<fpgamap::gen::ModRun>::service::':
        'while the slope table is written or a changed modulation waits for a file load',
    r'^<dmm::session::Asked>::keys$': 'while a :DMM set waits for its frames, with the link idle',
}


def pass_check(e, lists=False, known=PASS_SLOW):
    """(rc, lines): the functions behind the fast block that a main-loop pass reaches."""
    slow_from = e.slow_from()
    start, fails = find_roots(PASS_ROOTS, e.name, e.starts, PASS_INLINED, e.calls)
    if fails:
        return 1, fails
    edges = pointer_edges(e)
    named = lambda table, a: next((r for r in table if re.search(r, e.name(a))), None)
    seen, _ = reach(start, edges, e.name, PASS_EVENT)
    lines, bad, used, events = [], 0, {}, 0
    for a in sorted(x for x in seen if x >= slow_from):
        if named(PASS_EVENT, a):
            events += 1
            continue
        r = named(known, a)
        if r:
            used.setdefault(r, []).append(a)
            if lists:
                lines.append('  every pass 0x%08x %5d B %s (%s)'
                             % (a, e.sizes[a], e.name(a)[:110], known[r]))
            continue
        bad += 1
        callers = sorted(e.name(c)[:80] for c in seen
                         if c < slow_from and a in edges(c) and not named(PASS_EVENT, c))
        lines.append('  %s in the main-loop pass 0x%08x %d B %s <- %s'
                     % (place(a), a, e.sizes[a], e.name(a)[:160], ' | '.join(callers) or 'main'))
    for r in known:
        if r not in used:
            bad += 1
            lines.append('  PASS_SLOW entry %s: no slow function of the pass matches, '
                         'take it out' % r)
    slow = [a for at in used.values() for a in at]
    lines.append('%s main-loop pass: %d reachable, %d finding(s), %d slow on an event, '
                 '%d slow in every pass (%d B, known)'
                 % ('FAIL' if bad else 'PASS', len(seen), bad, events, len(slow),
                    sum(e.sizes[a] for a in slow)))
    return (1 if bad else 0), lines


def pass_selftest():
    """pass_check on a crafted main: the compare that a pass function calls lies in slow flash,
    under the name it had in an image that carried this fault (a closure of core, the generator type
    as its argument: the ALLOW pattern of the GEN screen matches it)."""
    from hot_calls_selftest import CALL_LEAF, craft   # it imports this module
    compare = ('<core::option::Option<&scope_core::gen_mod::GenMod>>::is_some_and::'
               '<<fpgamap::gen::ModRun>::sync_due::{closure#0}>')
    known = {r'^known$': 'k'}
    STEXT = SLOW - 0x1000
    cases = [('compare in slow flash', compare, SLOW + 0x100, {}, 1, 'SLOW in the main-loop pass'),
             ('compare in fast flash', compare, 0x8000300, {}, 0, 'PASS'),
             ('compare behind the fast block', compare, STEXT + 0x100, {}, 1, 'NO PLACE'),
             ('an event function', 'hds307s_fw::pass::image::lock_poll', SLOW + 0x100, {}, 0,
              'PASS'),
             ('a known call', 'known', SLOW + 0x100, known, 0, 'PASS'),
             ('a known call, now fast', 'known', 0x8000300, known, 1, 'PASS_SLOW entry')]
    good = 0
    for what, callee, at, table, want, text in cases:
        nm = '%08x T _stext\n08000100 00000008 T main_fn\n08000200 00000008 T timed\n%08x 00000060 T callee' % (STEXT, at)
        dis = '\n'.join(['08000100 <main_fn>:', ' 8000100:\tbl\t8000200 <timed>',
                         ' 8000104:\tbx\tlr', '08000200 <timed>:',
                         ' 8000200:\tbl\t%x <callee>' % at, ' 8000204:\tbx\tlr',
                         '%08x <callee>:' % at, ' %x:\tbx\tlr' % at])
        e = Elf(None, (nm, dis, craft(CALL_LEAF)[2]))
        e.dem.update(main_fn='hds307s_fw::__cortex_m_rt_main', callee=callee,
                     timed='hds307s_fw::pass::acq::pass_timed::<B>')
        rc, lines = pass_check(e, known=table)
        ok = rc == want and any(l.strip().startswith(text) for l in lines)
        good += ok
        print('%s  pass: %s -> rc %d' % ('ok  ' if ok else 'FAIL', what, rc))
    print('SELFTEST hot_calls pass %d/%d' % (good, len(cases)))
    return 0 if good == len(cases) else 1
