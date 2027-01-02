-- SPDX-License-Identifier: GPL-3.0-or-later
-- Vehicle fixtures for an isolated Native benchmark.
local started = __START_EPOCH_MS__ / 1000
local cases = {
__CASES__
}
local current, index, state, done = nil, 0, nil, false
local previousSecond, clockAtSecond
local leftRight = vise.joaat("INPUT_VEH_MOVE_LR")
local retired = {}
local populationConfigured = false
local lastWantedReset
local densityNatives = {
    "VEHICLE::SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
    "VEHICLE::SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
    "VEHICLE::SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
    "VEHICLE::_SET_VEHICLE_DENSITY_MULTIPLIER_ON_ROADS_THIS_FRAME",
    "PED::SET_PED_DENSITY_MULTIPLIER_THIS_FRAME",
    "PED::SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME",
    "PED::_SET_WANDERING_PED_DENSITY_MULTIPLIER_THIS_FRAME",
}

local function native(name, signature, ...)
    local ok, a, b, c = pcall(vise.native.call, name, signature, ...)
    if ok then return a, b, c end
    return nil
end

local function seconds()
    local whole, now = vise.time.now(), vise.time.clock()
    if whole ~= previousSecond then
        if previousSecond then clockAtSecond = now end
        previousSecond = whole
    end
    return whole - started + (clockAtSecond and math.min(now - clockAtSecond, 0.999) or 0)
end

local function fmt(value)
    if type(value) ~= "number" or value ~= value then return "NA" end
    return string.format("%.5f", value)
end

local function status(name, value)
    vise.log("fleet-drive|status|" .. name .. "|" .. value)
end

local function exists(entity)
    return entity and vise.native.handle_valid(entity)
        and native("ENTITY::DOES_ENTITY_EXIST", "h->b", entity)
end

local function suppressPopulation()
    if not populationConfigured then
        populationConfigured = true
        local cap = pcall(vise.native.call, "VEHICLE::_SET_VEHICLE_DENSITY_MULTIPLIER_CAP", "f32->", 0)
        local vehicles = pcall(vise.native.call, "VEHICLE::_CLEAR_AMBIENT_VEHICLE_POPULATION", "->")
        local peds = pcall(vise.native.call, "PED::_CLEAR_ALL_PED_POPULATION", "b,b,b->", true, true, true)
        native("VEHICLE::SET_RANDOM_BOATS", "b->", false)
        native("VEHICLE::SET_RANDOM_TRAINS", "b->", false)
        local airport = pcall(vise.native.call, "VEHICLE::SET_ALL_VEHICLE_GENERATORS_ACTIVE_IN_AREA",
            "v3,v3,b->", -3240, -760, -35, -2420, 240, 480, false)
        local marina = pcall(vise.native.call, "VEHICLE::SET_ALL_VEHICLE_GENERATORS_ACTIVE_IN_AREA",
            "v3,v3,b->", 2150, 265, -20, 2500, 660, 120, false)
        native("MISC::CLEAR_OVERRIDE_WEATHER", "->")
        local sky = pcall(vise.native.call, "MISC::SET_WEATHER_TYPE", "u32->", vise.joaat("EXTRASUNNY"))
        local frozen = pcall(vise.native.call, "MISC::_SET_WEATHER_TYPE_FROZEN", "b->", true)
        local wind = pcall(vise.native.call, "MISC::SET_WIND_SPEED", "f32->", 0)
        vise.log(string.format("fleet-world|population|cap=%s|vehicle_sweep=%s|ped_sweep=%s",
            tostring(cap), tostring(vehicles), tostring(peds)))
        vise.log(string.format("fleet-world|weather|clear=%s|frozen=%s|wind_zero=%s",
            tostring(sky), tostring(frozen), tostring(wind)))
        vise.log(string.format("fleet-world|generators|airport=%s|marina=%s", tostring(airport), tostring(marina)))
    end
    for _, name in ipairs(densityNatives) do
        native(name, "f32->", 0)
    end
end

local function sweepCourse(name, x, y, z, keep, ped, heading, travel, width, vertical)
    local count = native("VISE::_POOL_SNAPSHOT", "i32->i32", 1)
    if type(count) ~= "number" or count < 0 or count > 1024 then return nil end
    local blocked = false
    for i = 0, count - 1 do
        local vehicle = native("VISE::_POOL_SNAPSHOT_AT", "i32,i32->h", 1, i)
        if vehicle ~= keep and exists(vehicle) then
            local vx, vy, vz = native("ENTITY::GET_ENTITY_COORDS", "h,b->v3", vehicle, true)
            if vx and vy and vz and (vx-x)^2 + (vy-y)^2 <= 330^2 and math.abs(vz-z) <= 165 then
                if math.abs(vz-z) <= vertical then
                    local dx, dy = vx-x, vy-y
                    local along = -math.sin(heading) * dx + math.cos(heading) * dy
                    local across = math.cos(heading) * dx + math.sin(heading) * dy
                    blocked = blocked or (along >= -width and along <= travel and math.abs(across) <= width)
                end
                if not state.worldVehicles[vehicle] then
                    local model = native("ENTITY::GET_ENTITY_MODEL", "h->u64", vehicle)
                    local driver = native("VEHICLE::GET_PED_IN_VEHICLE_SEAT", "h,i32->h", vehicle, -1)
                    if driver ~= ped then
                        state.worldVehicles[vehicle] = true
                        native("ENTITY::SET_ENTITY_AS_MISSION_ENTITY", "h,b,b->", vehicle, true, true)
                        native("ENTITY::DELETE_ENTITY", "buf->", buffer.fromstring(vehicle))
                        vise.log(table.concat({"fleet-world", "foreign_vehicle", name, tostring(model),
                            fmt(vx), fmt(vy), fmt(vz), if exists(vehicle) then "pending" else "removed"}, "|"))
                    end
                else
                    local driver = native("VEHICLE::GET_PED_IN_VEHICLE_SEAT", "h,i32->h", vehicle, -1)
                    if driver ~= ped then
                        native("ENTITY::_DELETE_ENTITY_DEFERRED", "h->", vehicle)
                    end
                end
            end
        end
    end
    return blocked
end

local function move(entity, x, y, z)
    native("STREAMING::REQUEST_COLLISION_AT_COORD", "v3->", x, y, z)
    native("ENTITY::SET_ENTITY_COORDS_NO_OFFSET", "h,v3,b,b,b,f32->",
        entity, x, y, z, false, false, false, 0)
end

local function removeRetired(ped)
    for i = #retired, 1, -1 do
        local item = retired[i]
        if item.request then
            local result, vehicle = native("VISE::_CREATE_RESULT", "u32->i32,h", item.request)
            if result == nil or result == 1 then continue end
            native("VISE::_CREATE_RELEASE", "u32->", item.request)
            item.request = nil
            item.vehicle = if result == 2 then vehicle else nil
        end
        local vehicle = item.vehicle
        local valid = vehicle and vise.native.handle_valid(vehicle)
        local present = valid and native("ENTITY::DOES_ENTITY_EXIST", "h->b", vehicle)
        if not valid or present == false then
            status(item.name, "vehicle_removal_confirmed")
            table.remove(retired, i)
        elseif present and not item.delete_requested then
            local driver = native("VEHICLE::GET_PED_IN_VEHICLE_SEAT", "h,i32->h", vehicle, -1)
            if driver and driver ~= ped and not exists(driver) then
                native("ENTITY::SET_ENTITY_AS_MISSION_ENTITY", "h,b,b->", vehicle, true, true)
                native("ENTITY::DELETE_ENTITY", "buf->", buffer.fromstring(vehicle))
                item.delete_requested = seconds()
            end
        elseif present and seconds() - item.delete_requested >= 0.3 and not item.deferred then
            local driver = native("VEHICLE::GET_PED_IN_VEHICLE_SEAT", "h,i32->h", vehicle, -1)
            if driver and driver ~= ped and not exists(driver) then
                native("ENTITY::_DELETE_ENTITY_DEFERRED", "h->", vehicle)
                item.deferred = true
            end
        end
    end
end

local function coordinates(family, lane)
    if family == "boat" or family == "jetski" then return 2260 + 8 * lane, 414.8, 1, 0 end
    if family == "plane" then return -2840 + 5 * lane, -273.3, 225, math.pi end
    if family == "helicopter" then return -2845 + 5 * lane, -273.3, 90, math.pi end
    return -2862 + 5 * lane, -273.3, 4.78, math.pi
end

local function waterAt(x, y, z)
    local surface = buffer.create(16)
    if not native("WATER::GET_WATER_HEIGHT_NO_WAVES", "v3,buf->b", x, y, z, surface) then return nil end
    return buffer.readf32(surface, 0)
end

local function chooseWaterLane(name, position)
    local selected, verified
    for _, offset in ipairs({ 272, 184, 96, 0 }) do
        local x, y = position.x + offset, position.y
        local water = waterAt(x, y, position.z)
        if water and waterAt(x + 16, y + 100, water) and waterAt(x, y - 25, water) then
            native("STREAMING::REQUEST_COLLISION_AT_COORD", "v3->", x, y, water)
            local ground = buffer.create(32)
            local known = native("MISC::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD", "v3,buf,u64->b", x, y, water + 45, ground, 0)
            local depth = if known then water - buffer.readf32(ground, 0) else nil
            if not selected or (depth and depth >= 7 and not verified) then
                selected = { x = x, y = y, z = water + 0.6, depth = depth }
                verified = depth and depth >= 7
            end
            if verified then break end
        end
    end
    if selected then
        vise.log(table.concat({"fleet-world", "water_lane", name, fmt(selected.x), fmt(selected.y), fmt(selected.depth),
            if verified then "depth_verified" else "open_water_unverified_depth"}, "|"))
        position.x, position.y, position.z = selected.x, selected.y, selected.z
    end
end

local function beginCase(case, ped)
    local name, hash, family, _, _, _, lane = unpack(case)
    vise.log("fleet-drive|start|" .. name .. "|" .. family)
    local registered = native("STREAMING::IS_MODEL_A_VEHICLE", "u64->b", hash)
    if not registered then
        status(name, "unregistered_in_title")
        return { ended = true }
    elseif family == "rail" then
        local rail = native("VEHICLE::IS_THIS_MODEL_A_TRAIN", "u64->b", hash)
        status(name, if rail then "rail_steering_not_applicable" else "rail_class_unconfirmed")
        return { ended = true }
    end
    local x, y, z, direction = coordinates(family, lane)
    if family == "boat" or family == "jetski" then
        native("WATER::_OVERRIDE_OCEAN_BEAUFORT_SCALE", "i32,b->", 0, true)
        status(name, "sea_state_beaufort_0")
    end
    move(ped, x + 5, y + 5, math.min(8, z + 1))
    native("ENTITY::FREEZE_ENTITY_POSITION", "h,b->", ped, true)
    return { x = x, y = y, z = z, direction = direction, trial = 0, sampled = -1, worldVehicles = {} }
end

local function closeCase(ped, note)
    if state and not state.ended then
        if note then status(current[1], note) end
        if state.vehicle then
            if native("VEHICLE::GET_PED_IN_VEHICLE_SEAT", "h,i32->h", state.vehicle, -1) == ped then
                native("TASK::CLEAR_PED_TASKS_IMMEDIATELY", "h,b,b->", ped, false, false)
                move(ped, state.x + 5, state.y + 5, math.min(8, state.z + 1))
            end
            table.insert(retired, { name = current[1], vehicle = state.vehicle })
        end
        if state.request and state.request > 0 then
            if state.vehicle then
                native("VISE::_CREATE_RELEASE", "u32->", state.request)
            else
                table.insert(retired, { name = current[1], request = state.request })
            end
        end
        native("ENTITY::FREEZE_ENTITY_POSITION", "h,b->", ped, false)
        state.ended = true
    end
end

vise.on_tick(function()
    if done or not vise.native.available() then return end
    suppressPopulation()
    local time = seconds()
    local nextCase = cases[index + 1]
    if index == 0 and (not nextCase or time < nextCase[4]) then return end
    local ped = native("PLAYER::PLAYER_PED_ID", "->h")
    if not exists(ped) then return end
    if not lastWantedReset or time - lastWantedReset >= 5 then
        native("PLAYER::SET_MAX_WANTED_LEVEL", "i32->", 0)
        native("PLAYER::CLEAR_PLAYER_WANTED_LEVEL", "h->", ped)
        native("PLAYER::SET_POLICE_IGNORE_PLAYER", "h,b->", ped, true)
        lastWantedReset = time
    end
    removeRetired(ped)
    if nextCase and time >= nextCase[4] then
        if state and not state.ended then closeCase(ped, "case_overrun") end
        index += 1
        current = nextCase
        state = beginCase(current, ped)
    end
    local name, hash, family, start, duration, trials = unpack(current)
    local phase = time - start
    if phase >= duration - 0.27 then
        if not state.ended then
            local result = if state.seated then "drive_completed" else "driver_seat_unconfirmed"
            if not state.seated and exists(state.vehicle) then
                local seats = native("VEHICLE::GET_VEHICLE_MODEL_NUMBER_OF_SEATS", "u64->i32", hash)
                local driverSlotFree = native("VEHICLE::IS_VEHICLE_SEAT_FREE", "h,i32->b", state.vehicle, -1)
                vise.log(table.concat({"fleet-world", "seat_audit", name, tostring(seats), tostring(driverSlotFree)}, "|"))
                if seats == 0 and driverSlotFree == false then result = "no_direct_driving_command" end
            end
            closeCase(ped, result)
        end
        if not nextCase and phase >= duration and #retired == 0 then
            vise.log("fleet-drive|done")
            done = true
        end
        return
    end
    if state.ended then return end
    local airborne = family == "plane" or family == "helicopter"
    local water = family == "boat" or family == "jetski"
    if not state.request and phase >= 0.55 then
        if #retired > 0 then
            if phase >= 1.65 then closeCase(ped, "previous_vehicle_removal_unconfirmed") end
            return
        end
        if water and not state.waterLaneChecked then
            chooseWaterLane(name, state)
            state.waterLaneChecked = true
        end
        do
            local blocked = sweepCourse(name, state.x, state.y, state.z, nil, ped, state.direction,
                24, if airborne then 32 else 12, if airborne then 32 else 8)
            if blocked ~= false and phase < 1.65 then return end
            if blocked ~= false then
                closeCase(ped, "course_blocked_before_spawn")
                return
            end
            status(name, "world_pool_scan_verified")
        end
        status(name, "previous_vehicle_clear_before_spawn")
        if water then
            local surface = waterAt(state.x, state.y, state.z)
            if surface then state.z = surface + 0.6 end
        end
        state.request = native("VISE::_CREATE_VEHICLE_TRACKED", "u64,v3,f32->u32",
            hash, state.x, state.y, state.z, state.direction) or 0
        if state.request == 0 then closeCase(ped, "spawn_request_rejected") end
    end
    if state.request and state.request > 0 and not state.seated then
        local result, vehicle = native("VISE::_CREATE_RESULT", "u32->i32,h", state.request)
        if result == 3 then
            closeCase(ped, "spawn_failed")
        elseif result == 2 and exists(vehicle) then
            if not state.vehicle then
                local actual = native("ENTITY::GET_ENTITY_MODEL", "h->u64", vehicle)
                state.vehicle = vehicle
                if string.lower(tostring(hash)) ~= string.lower(tostring(actual)) then
                    closeCase(ped, "spawn_model_mismatch")
                    return
                end
                status(name, "spawned")
                if family == "passive" then
                    local seat = native("VEHICLE::IS_VEHICLE_SEAT_FREE", "h,i32->b", vehicle, -1)
                    if seat then status(name, "passive_asset_driver_slot_reported") end
                    closeCase(ped, if seat then "passive_asset_driveability_flag" else "no_direct_driving_command")
                    return
                end
                native("ENTITY::FREEZE_ENTITY_POSITION", "h,b->", ped, false)
                native("ENTITY::FREEZE_ENTITY_POSITION", "h,b->", vehicle, false)
                native("PED::SET_PED_INTO_VEHICLE", "h,h,i32->", ped, vehicle, -1)
                state.seatRequestedAt = phase
            elseif state.seatRequestedAt and phase - state.seatRequestedAt >= 0.4
                and native("VEHICLE::GET_PED_IN_VEHICLE_SEAT", "h,i32->h", vehicle, -1) ~= ped then
                native("PED::SET_PED_INTO_VEHICLE", "h,h,i32->", ped, vehicle, -1)
                state.seatRequestedAt = nil
            end
            if native("VEHICLE::GET_PED_IN_VEHICLE_SEAT", "h,i32->h", vehicle, -1) == ped then
                state.seated = true
                status(name, "driver_confirmed")
                native("VEHICLE::SET_VEHICLE_ENGINE_ON", "h,b,b,b->", vehicle, true, true, false)
                if family == "helicopter" then native("VEHICLE::SET_HELI_BLADES_FULL_SPEED", "h->", vehicle) end
            end
        elseif phase >= math.min(5.5, duration - 0.8) then
            closeCase(ped, "spawn_timed_out")
        end
    end
    if not state.seated or not exists(state.vehicle) then return end
    local vehicle = state.vehicle
    local trial = trials[state.trial + 1]
    if trial and phase >= trial[2] - (if trial[8] then 1.5 else 0.32) then
        state.trial += 1
        state.paced = false
        state.needsSpeed = trial[8]
        state.courseBlocked = false
        state.collisionLogged = false
        local x, y, z = state.x, state.y, state.z
        do
            -- Both directions use the same station. Spread successive pairs across the test area.
            local station = math.floor((state.trial - 1) / 2)
            local lateral = if water then (station % 3) * 8 else (station % 3 - 1) * 6
            local along = if water then 0 else math.floor(station / 3) * 16
            x += lateral
            y += along
            if airborne then z += station % 3 * 10 end
            vise.log(table.concat({"fleet-drive", "section", name, state.trial, trial[6], fmt(x), fmt(y), fmt(z)}, "|"))
        end
        do
            local distance = trial[7] * (trial[4] + 0.35)
            local blocked = sweepCourse(name, x, y, z, vehicle, ped, state.direction, distance + 12,
                if airborne then 32 else 8 + math.min(15, distance * 0.2), if airborne then 40 else 8)
            state.courseBlocked = blocked ~= false
            state.lastSweep = phase
        end
        move(vehicle, x, y, z)
        native("ENTITY::SET_ENTITY_ANGULAR_VELOCITY", "h,v3->", vehicle, 0, 0, 0)
        native("ENTITY::SET_ENTITY_ROTATION", "h,v3,i32,b->", vehicle, 0, 0, state.direction, 2, true)
        if not airborne and not water then
            native("VEHICLE::SET_VEHICLE_ON_GROUND_PROPERLY", "h,b,i32,b->b", vehicle, true, 0, true)
        end
        native("VEHICLE::SET_VEHICLE_FORWARD_SPEED", "h,f32,b->", vehicle, if trial[8] then 0 else trial[7], false)
    end
    trial = trials[state.trial]
    if trial and state.needsSpeed and phase >= trial[2] - 0.32 then
        native("VEHICLE::SET_VEHICLE_FORWARD_SPEED", "h,f32,b->", vehicle, trial[7], false)
        state.needsSpeed = false
    end
    if not trial or phase - state.sampled < 0.034 then return end
    local sampleTime = phase - trial[2]
    if sampleTime < -0.15 or sampleTime > trial[4] + 0.16 then return end
    state.sampled = phase
    if phase - state.lastSweep >= 0.25 then
        local x, y, z = native("ENTITY::GET_ENTITY_COORDS", "h,b->v3", vehicle, true)
        local heading = native("ENTITY::GET_ENTITY_HEADING", "h->f32", vehicle)
        if x and y and z and heading then
            state.courseBlocked = sweepCourse(name, x, y, z, vehicle, ped, heading,
                14 + trial[3] * 0.4, if airborne then 32 else 10, if airborne then 40 else 8) ~= false or state.courseBlocked
        end
        state.lastSweep = phase
    end
    local command = native("PAD::GET_CONTROL_NORMAL", "i32,u32->f32", 0, leftRight)
    if water and not state.paced
        and sampleTime >= -0.15 and sampleTime <= -0.06 and command and math.abs(command) <= 0.02 then
        native("VEHICLE::SET_VEHICLE_FORWARD_SPEED", "h,f32,b->", vehicle, trial[7], false)
        state.paced = true
    end
    local speed = native("ENTITY::GET_ENTITY_SPEED", "h->f32", vehicle)
    if family == "helicopter" then
        local x, y = native("ENTITY::GET_ENTITY_SPEED_VECTOR", "h,b->v3", vehicle, false)
        if x and y then speed = math.sqrt(x * x + y * y) end
    end
    if not airborne and speed and speed > 3 and not state.direction_checked then
        local _, forward = native("ENTITY::GET_ENTITY_SPEED_VECTOR", "h,b->v3", vehicle, true)
        if forward then
            state.direction_checked = true
            status(name, if forward >= 0.65 * speed then "forward_motion_confirmed" else "forward_motion_unconfirmed")
        end
    end
    local pitch, roll, yaw = native("ENTITY::GET_ENTITY_ROTATION", "h,i32->v3", vehicle, 2)
    local heading = native("ENTITY::GET_ENTITY_HEADING", "h->f32", vehicle)
    local timer = native("MISC::GET_GAME_TIMER", "->i32")
    local driver = native("VEHICLE::GET_PED_IN_VEHICLE_SEAT", "h,i32->h", vehicle, -1) == ped
    local collided = native("ENTITY::HAS_ENTITY_COLLIDED_WITH_ANYTHING", "h->b", vehicle)
    if collided and sampleTime >= 0 and not state.collisionLogged then
        state.collisionLogged = true
        local x, y, z = native("ENTITY::GET_ENTITY_COORDS", "h,b->v3", vehicle, true)
        vise.log(table.concat({"fleet-world", "contact", name, state.trial, fmt(x), fmt(y), fmt(z),
            if state.courseBlocked then "foreign_vehicle_nearby" else "unknown_contact"}, "|"))
    end
    local domain = if water then native("ENTITY::IS_ENTITY_IN_WATER", "h->b", vehicle)
        elseif airborne then native("ENTITY::IS_ENTITY_IN_AIR", "h->b", vehicle)
        else native("ENTITY::IS_ENTITY_IN_AIR", "h->b", vehicle) == false
    vise.log(table.concat({"fleet-drive", "sample", name, state.trial, fmt(sampleTime), fmt(timer),
        fmt(speed), fmt(heading or yaw), fmt(roll), fmt(pitch), fmt(command or 0),
        if domain and driver and collided ~= nil then 1 else 0, if collided then 1 else 0,
        if state.courseBlocked then 1 else 0}, "|"))
end)
