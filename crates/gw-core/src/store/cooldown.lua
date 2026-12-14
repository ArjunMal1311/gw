-- Rest a key, but never shorten a rest that already lasts longer.
-- KEYS[1]: the cooldown name. ARGV: until_ms, reason, set_ms, expire_ms.
local current = tonumber(redis.call("HGET", KEYS[1], "until_ms") or "0")
if tonumber(ARGV[1]) > current then
  redis.call("HSET", KEYS[1], "until_ms", ARGV[1], "reason", ARGV[2], "set_ms", ARGV[3])
  redis.call("PEXPIRE", KEYS[1], ARGV[4])
end
return 1
