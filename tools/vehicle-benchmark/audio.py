# SPDX-License-Identifier: GPL-3.0-or-later
"""Optional Windows 11 output routing for the isolated game only."""

import ctypes as ct
import time
import uuid
from contextlib import contextmanager
from native import powershell

PTR = ct.c_void_p
UINT = ct.c_uint32
HRESULT = ct.c_long
com = ct.WinDLL("combase")
ole = ct.OleDLL("ole32")
com.WindowsCreateString.argtypes = [ct.c_wchar_p, UINT, ct.POINTER(PTR)]
com.WindowsDeleteString.argtypes = [PTR]
com.WindowsGetStringRawBuffer.argtypes = [PTR, ct.POINTER(UINT)]
com.WindowsGetStringRawBuffer.restype = ct.c_wchar_p
com.RoGetActivationFactory.argtypes = [PTR, PTR, ct.POINTER(PTR)]


def guid(value):
    return (ct.c_ubyte * 16).from_buffer_copy(uuid.UUID(value).bytes_le)


def check(result):
    if result < 0:
        raise OSError(f"Windows audio HRESULT 0x{result & 0xFFFFFFFF:08X}")


def method(interface, slot, result, *types):
    table = ct.cast(interface, ct.POINTER(ct.POINTER(PTR))).contents
    return ct.WINFUNCTYPE(result, PTR, *types)(table[slot])


@contextmanager
def owned(interface):
    try:
        yield interface
    finally:
        if interface:
            method(interface, 2, UINT)(interface)


@contextmanager
def hstring(value):
    result = PTR()
    check(com.WindowsCreateString(ct.c_wchar_p(value), UINT(len(value)), ct.byref(result)))
    try:
        yield result
    finally:
        com.WindowsDeleteString(result)


def route_game(pid, endpoint):
    # Windows 11 AudioPolicyConfig layout documented by EarTrumpet.
    policy_id = guid("ab3d4648-e242-459f-b02f-541c70306324")
    policy = PTR()
    with hstring("Windows.Media.Internal.AudioPolicyConfig") as name:
        check(com.RoGetActivationFactory(name, ct.byref(policy_id), ct.byref(policy)))
    render_interface = "{e6327cad-dcec-4949-ae8a-991e976a79d2}"
    device_path = f"\\\\?\\SWD#MMDEVAPI#{endpoint}#{render_interface}"
    with owned(policy), hstring(device_path) as device:
        set_endpoint = method(policy, 25, HRESULT, UINT, UINT, UINT, PTR)
        get_endpoint = method(policy, 26, HRESULT, UINT, UINT, UINT, ct.POINTER(PTR))
        for role in (0, 1):  # Console and multimedia playback.
            try:
                check(set_endpoint(policy, pid, 0, role, device))
            except OSError as error:
                raise OSError(f"{error} for playback role {role}, route {device_path!r}") from error
            reported = PTR()
            check(get_endpoint(policy, pid, 0, role, ct.byref(reported)))
            try:
                description = com.WindowsGetStringRawBuffer(reported, None)
                if not description or endpoint.lower() not in description.lower():
                    raise OSError(f"Windows did not apply the requested playback route for role {role}")
            finally:
                com.WindowsDeleteString(reported)


def active_on_game(pid, endpoint):
    enumerator = PTR()
    klass = guid("bcde0395-e52f-467c-8e3d-c4579291692e")
    interface = guid("a95664d2-9614-4f35-a746-de8db63617e6")
    ole.CoCreateInstance(ct.byref(klass), None, UINT(23), ct.byref(interface), ct.byref(enumerator))
    with owned(enumerator):
        device = PTR()
        get_device = method(enumerator, 5, HRESULT, ct.c_wchar_p, ct.POINTER(PTR))
        check(get_device(enumerator, endpoint, ct.byref(device)))
        with owned(device):
            manager = PTR()
            interface = guid("77aa99a0-1bd6-484f-8bc7-2c654c9a9b6f")
            activate = method(device, 3, HRESULT, PTR, UINT, PTR, ct.POINTER(PTR))
            check(activate(device, ct.byref(interface), 23, None, ct.byref(manager)))
        with owned(manager):
            sessions = PTR()
            check(method(manager, 5, HRESULT, ct.POINTER(PTR))(manager, ct.byref(sessions)))
        with owned(sessions):
            count = ct.c_int()
            check(method(sessions, 3, HRESULT, ct.POINTER(ct.c_int))(sessions, ct.byref(count)))
            get_session = method(sessions, 4, HRESULT, ct.c_int, ct.POINTER(PTR))
            for index in range(count.value):
                session = PTR()
                check(get_session(sessions, index, ct.byref(session)))
                with owned(session):
                    state = ct.c_int()
                    check(method(session, 3, HRESULT, ct.POINTER(ct.c_int))(session, ct.byref(state)))
                    if state.value != 1:
                        continue
                    details = PTR()
                    interface = guid("bfb7ff88-7239-4fc9-8fa2-07c950be9c6d")
                    query = method(session, 0, HRESULT, PTR, ct.POINTER(PTR))
                    check(query(session, ct.byref(interface), ct.byref(details)))
                    with owned(details):
                        owner = UINT()
                        check(method(details, 14, HRESULT, ct.POINTER(UINT))(details, ct.byref(owner)))
                        if owner.value == pid:
                            return True
    return False


def device_id(name):
    result = powershell(
        r"""
        $devices = @(Get-PnpDevice -Class AudioEndpoint -PresentOnly | Where-Object {
            $_.FriendlyName -eq $env:FLEET_AUDIO -and $_.InstanceId -like 'SWD\MMDEVAPI\{0.0.0.*'
        })
        if ($devices.Count -ne 1) {throw 'Expected one matching output device'}
        ($devices[0].InstanceId -split '\\')[-1].ToLowerInvariant()
        """, FLEET_AUDIO=name)
    if not result.startswith("{0.0.0."):
        raise ValueError(f"No playback device matching {name!r}")
    return result


def route(child, endpoint):
    check(com.RoInitialize(1))
    try:
        # Windows can reject the initial request until the app has an audio session.
        for retry in range(80):
            if child.poll() is not None:
                raise RuntimeError("The game exited before audio verification")
            try:
                route_game(child.pid, endpoint)
            except OSError as error:
                if "0x80070057" not in str(error):
                    raise
            else:
                break
            time.sleep(0.25)
        else:
            raise OSError("Windows could not route the game to the requested output")
        for _ in range(80):
            if active_on_game(child.pid, endpoint):
                print(f"Verified audio output for Native PID {child.pid}", flush=True)
                return
            if child.poll() is not None:
                break
            time.sleep(0.5)
        raise OSError("No active game session on the requested audio output")
    finally:
        com.RoUninitialize()
