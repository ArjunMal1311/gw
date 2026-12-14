-- Choose a free key and count the call, in one step (Redis runs a script without
-- interruption, so two requests can never take the same last free slot).
-- Must behave exactly like `pick` in memory.rs. Store names: see names.rs.
--
-- ARGV: base, resource, now_ms, minute, minute_end_ms, day, reset_ms,
--       rpm_limit (0 = none), rpd_limit (0 = none), minute_ttl, day_ttl, key ids...
-- Returns {"key", id} or {"wait", milliseconds}.

local base, res = ARGV[1], ARGV[2]
local now, minute, minute_end = tonumber(ARGV[3]), ARGV[4], tonumber(ARGV[5])
local day, reset_at = ARGV[6], tonumber(ARGV[7])
local rpm, rpd = tonumber(ARGV[8]), tonumber(ARGV[9])
local minute_ttl, day_ttl = tonumber(ARGV[10]), tonumber(ARGV[11])
local first_key = 12
local n = #ARGV - first_key + 1
if n <= 0 then return {"wait", "60000"} end

local function resting_until(name)
  local until_ms = tonumber(redis.call("HGET", name, "until_ms") or "0")
  if until_ms > now then return until_ms end
  return 0
end

local start = redis.call("INCR", base .. ":rr:" .. res)
local best_wait = -1
for i = 0, n - 1 do
  local key = ARGV[first_key + ((start + i) % n)]
  local resting = math.max(resting_until(base .. ":cool:" .. key),
                           resting_until(base .. ":coolr:" .. key .. ":" .. res))
  local rpm_name = base .. ":rpm:" .. minute .. ":" .. key .. ":" .. res
  local rpd_name = base .. ":rpd:" .. day .. ":" .. key .. ":" .. res
  local wait
  if resting > now then
    wait = resting - now
  elseif rpm > 0 and tonumber(redis.call("GET", rpm_name) or "0") >= rpm then
    wait = minute_end - now
  elseif rpd > 0 and tonumber(redis.call("GET", rpd_name) or "0") >= rpd then
    wait = reset_at - now
  else
    redis.call("INCR", rpm_name)
    redis.call("EXPIRE", rpm_name, minute_ttl)
    redis.call("INCR", rpd_name)
    redis.call("EXPIRE", rpd_name, day_ttl)
    return {"key", key}
  end
  if best_wait < 0 or wait < best_wait then best_wait = wait end
end
if best_wait < 1 then best_wait = 1 end
return {"wait", tostring(best_wait)}
