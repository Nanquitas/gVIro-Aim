/* SPDX-License-Identifier: GPL-3.0-or-later
   Checks the layouts written out in src/pengvin/abi.rs against PengVIn's header.
   tests/check.sh passes the host table offsets from abi.rs in abi_offsets.h. */
#include <stddef.h>
#include "pengvin_mod.h"

#define SAME(what, number) _Static_assert((what) == (number), #what " is not " #number)
#define HOST(field, number) SAME(offsetof(pengvin_host_api_t, field), number)
#include "abi_offsets.h"

SAME(offsetof(pengvin_regs_t, rcx), REGS_RCX);

/* The numbers below are the ones Rust gives the structs in abi.rs, which a
   test there (`layouts_match_the_header_check`) holds to the same values. */
SAME(sizeof(pengvin_utf8_t), 16);
SAME(offsetof(pengvin_natives_api_t, exists), 8);
SAME(offsetof(pengvin_natives_api_t, invoke), 16);
SAME(offsetof(pengvin_natives_api_t, on_script_thread), 24);
SAME(offsetof(pengvin_memory_api_t, write), 8);
SAME(offsetof(pengvin_hooks_api_t, stage_entry), 16);
SAME(sizeof(pengvin_pad_t), 28);
SAME(offsetof(pengvin_pad_t, left_trigger), 4);
SAME(offsetof(pengvin_pad_t, right_y), 24);
SAME(offsetof(pengvin_input_api_t, pad_state), 32);
SAME(offsetof(pengvin_input_api_t, pad_vendor), 40);
SAME(offsetof(pengvin_input_api_t, window_focused), 64);
SAME(offsetof(pengvin_input_ext_api_t, inject_key), 16);
SAME(offsetof(pengvin_input_more_api_t, pad_extras), 16);
SAME(offsetof(pengvin_input_more_api_t, rumble), 32);
SAME(offsetof(pengvin_programs_api_t, run), 8);
SAME(sizeof(pengvin_program_run_t), 32);
SAME(offsetof(pengvin_program_run_t, flags), 24);
SAME(sizeof(pengvin_program_started_t), 48);
SAME(offsetof(pengvin_program_started_t, output), 8);
SAME(offsetof(pengvin_http_api_t, get), 8);
SAME(sizeof(pengvin_http_get_t), 72);
SAME(offsetof(pengvin_http_get_t, body_cap), 48);
SAME(offsetof(pengvin_http_get_t, user), 64);
SAME(sizeof(pengvin_http_answer_t), 32);
SAME(offsetof(pengvin_http_answer_t, body), 16);
SAME(offsetof(pengvin_overlay_t, width), 16);
SAME(offsetof(pengvin_overlay_t, rect), 24);
SAME(offsetof(pengvin_overlay_t, outline), 32);
SAME(offsetof(pengvin_overlay_t, text), 48);
SAME(offsetof(pengvin_overlay_t, measure), 56);
SAME(sizeof(pengvin_mod_callbacks_t), 64);
SAME(offsetof(pengvin_mod_callbacks_t, tick), 16);
SAME(offsetof(pengvin_mod_callbacks_t, on_gamepad), 48);
SAME(offsetof(pengvin_mod_callbacks_t, shutdown), 56);
SAME(sizeof(pengvin_actions_api_t), 16);
SAME(offsetof(pengvin_action_desc_t, id), 8);
SAME(offsetof(pengvin_action_desc_t, default_key), 56);
SAME(offsetof(pengvin_action_desc_t, consume), 58);
SAME(offsetof(pengvin_action_desc_t, default_pad), 60);
SAME(offsetof(pengvin_action_desc_t, callback), 64);
SAME(sizeof(pengvin_action_desc_t), 80);
SAME(sizeof(pengvin_config_api_t), 112);
SAME(offsetof(pengvin_config_api_t, get_bool), 48);
SAME(offsetof(pengvin_config_api_t, set_choice), 104);

SAME(PENGVIN_MOD_ABI_VERSION, 1);
SAME(PENGVIN_LOG_ERROR, 0);
SAME(PENGVIN_LOG_WARN, 1);
SAME(PENGVIN_LOG_INFO, 2);
SAME(PENGVIN_LOG_DEBUG, 3);
SAME(PENGVIN_PAD_MENU, 1 << 0);
SAME(PENGVIN_PAD_VIEW, 1 << 1);
SAME(PENGVIN_PAD_A, 1 << 2);
SAME(PENGVIN_PAD_Y, 1 << 5);
SAME(PENGVIN_PAD_DPAD_UP, 1 << 6);
SAME(PENGVIN_PAD_DPAD_DOWN, 1 << 7);
SAME(PENGVIN_PAD_DPAD_LEFT, 1 << 8);
SAME(PENGVIN_PAD_DPAD_RIGHT, 1 << 9);
SAME(PENGVIN_MOD_SHIFT, 1 << 1);
SAME(PENGVIN_PROGRAM_NETWORK, 1);
