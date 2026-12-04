--[[
	ArcHive Inc - Server-side Anti-Cheat (v2 + quarantine + optional Rust bridge)
	Detects speed hacking, teleports, rapid fire, and aimbot-like accuracy.
	Place this Script in ServerScriptService.

	Punishment tiers (by strike total):
	  flag        -> logged only
	  quarantine  -> Config.Quarantine.Threshold: the player's replication focus is
	                 moved far away for a while, so their client stops receiving the
	                 world around them (needs Workspace.StreamingEnabled)
	  kick        -> Config.KickThreshold: removed from the game

	What changed from v1:
	  * Speed is measured horizontally, so falling is no longer flagged.
	  * One sampling loop for all players (every SampleInterval seconds).
	  * Grace period after joining/respawning, plus a hook for your own teleports.
	  * Strike system: violations add strikes that expire; punishments need several.
	  * Hits are verified by a SERVER raycast, not trusted from the client.
	  * Per-weapon fire rates, with tolerance for network jitter.
	  * DryRun mode: log only, never punish. Leave it on until you've tuned the numbers.
	  * Optional bridge: forwards events to the Rust service (Config.Bridge).
	    Off by default. These local checks always keep working without it.

	Client contract:
	  ReplicatedStorage.ShotFired:FireServer(weaponName: string, direction: Vector3)
	  `direction` is the aim direction from the player's head.

	Authorized teleports (checkpoints, portals, etc.). Before moving a player from
	another server script, tell the anti-cheat:
	  game.ServerStorage.AntiCheatGrace:Fire(player, 3)  -- 3 seconds of leniency

	Reports from other server scripts (for example HitValidator) come in through
	game.ServerStorage.AntiCheatReport:Fire(player, kind, detail). `kind` must be a
	key of StrikeWeights below.

	While quarantined, a player has the attribute "AntiCheatQuarantined" = true.
	Your UI can read it to tell them what's happening.
]]

local Players = game:GetService("Players")
local RunService = game:GetService("RunService")
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local ServerStorage = game:GetService("ServerStorage")
local HttpService = game:GetService("HttpService")

-- ---------------------------------------------------------------------------
-- Configuration
-- ---------------------------------------------------------------------------
local Config = {
	DryRun = true,                  -- true = log only, never quarantine or kick

	SampleInterval = 0.25,          -- seconds between movement checks
	SpeedLimit = 50,                -- max horizontal studs/second
	SpeedTolerance = 0.15,          -- extra 15% allowed to absorb lag
	TeleportDistanceLimit = 100,    -- single-sample jump (studs) treated as a teleport
	MaxSampleGap = 2,               -- bigger gaps (lag spikes) reset the baseline
	GracePeriod = 3,                -- seconds of leniency after join/respawn

	DefaultShotInterval = 0.1,      -- min seconds between shots (unlisted weapons)
	ShotIntervalTolerance = 0.8,    -- interval must be >= min * this (jitter allowance)
	-- List every weapon here with its real minimum time between shots.
	-- Unlisted names are all treated as one "default" weapon.
	WeaponShotIntervals = {
		-- Rifle = 0.1,
		-- Shotgun = 0.9,
	},
	MaxShotRange = 500,             -- studs, for the server-side hit raycast

	AimWindow = 30,                 -- how many recent shots count toward accuracy
	AimMinShots = 20,               -- shots needed in the window before judging
	AimAccuracyThreshold = 0.95,    -- flag accuracy above this

	StrikeWindow = 120,             -- seconds before a strike expires
	KickThreshold = 5,              -- total strike weight that triggers a kick

	-- Temporary punishment between flagging and kicking. Needs
	-- Workspace.StreamingEnabled; otherwise it switches itself off at startup.
	Quarantine = {
		Enabled = true,
		Threshold = 3,              -- strike total that triggers it (must be below KickThreshold)
		Duration = 45,              -- seconds
		-- Where the player's replication focus is sent. Pick somewhere far from
		-- anything in your map.
		FocusPosition = Vector3.new(0, 25000, 0),
	},

	-- Optional connection to the Rust service. See the setup steps in the repo.
	Bridge = {
		Enabled = false,
		Url = "https://your-server.example.com", -- no trailing slash
		SecretName = "AntiCheatKey",             -- name of the secret in Creator Hub
		FlushInterval = 2,                       -- seconds between uploads
		MaxQueue = 3000,                         -- events held while uploading fails
		ApplyKicks = false,                      -- false = Rust kick verdicts are only logged
		ApplyQuarantine = false,                 -- false = Rust quarantine verdicts are only logged
	},
}

local StrikeWeights = {
	Speed = 1,
	RapidFire = 1,
	Teleport = 2,
	Aimbot = 2,
	-- Reported by HitValidator:
	HitRate = 1,
	InvalidHit = 2,
	WallShot = 1,
}

-- ---------------------------------------------------------------------------
-- State
-- ---------------------------------------------------------------------------
local states = {}

local function newState()
	return {
		lastPos = nil,
		lastTime = nil,
		graceUntil = 0,
		lastShot = {},
		recentShots = {},
		strikes = {},
		quarantineUntil = nil,
	}
end

local function resetBaseline(state, grace)
	state.lastPos = nil
	state.lastTime = nil
	state.graceUntil = os.clock() + (grace or Config.GracePeriod)
end

-- ---------------------------------------------------------------------------
-- Quarantine (replication-focus culling)
-- ---------------------------------------------------------------------------
-- With instance streaming, the server only sends a player the world around
-- their replication focus (normally their character). Pointing the focus at an
-- empty, far-away part stops the world from streaming to them.
local focusPart = nil

local function getFocusPart()
	if focusPart and focusPart.Parent then
		return focusPart
	end
	local part = Instance.new("Part")
	part.Name = "AntiCheatQuarantineFocus"
	part.Anchored = true
	part.CanCollide = false
	part.CanQuery = false
	part.CanTouch = false
	part.Transparency = 1
	part.Size = Vector3.new(1, 1, 1)
	part.Position = Config.Quarantine.FocusPosition
	part.Parent = workspace
	focusPart = part
	return part
end

local function startQuarantine(player, state, duration)
	state.quarantineUntil = os.clock() + duration

	if Config.DryRun then
		warn(string.format("[Anti-Cheat] DRY RUN: would quarantine %s for %ds", player.Name, duration))
		return
	end

	warn(string.format("[Anti-Cheat] %s quarantined for %ds", player.Name, duration))
	player:SetAttribute("AntiCheatQuarantined", true)
	local ok, err = pcall(function()
		player.ReplicationFocus = getFocusPart()
	end)
	if not ok then
		warn("[Anti-Cheat] Could not set ReplicationFocus: " .. tostring(err))
	end
end

local function endQuarantine(player, state)
	state.quarantineUntil = nil

	if not Config.DryRun then
		warn(string.format("[Anti-Cheat] %s released from quarantine", player.Name))
		player:SetAttribute("AntiCheatQuarantined", nil)
		pcall(function()
			player.ReplicationFocus = nil -- back to following their character
		end)
	end

	resetBaseline(state) -- grace period, so quarantine side effects aren't judged
end

-- Returns true while the player is quarantined (and releases them when it ends).
local function updateQuarantine(player, state, now)
	local untilTime = state.quarantineUntil
	if not untilTime then
		return false
	end
	if now < untilTime then
		state.lastPos = nil
		state.lastTime = nil
		return true
	end
	endQuarantine(player, state)
	return false
end

-- ---------------------------------------------------------------------------
-- Bridge: queue events and upload them to the Rust service
-- ---------------------------------------------------------------------------
local eventQueue = {}

local function queueEvent(event)
	if not Config.Bridge.Enabled then
		return
	end
	if #eventQueue >= Config.Bridge.MaxQueue then
		return -- service unreachable for a while: drop new events instead of growing forever
	end
	table.insert(eventQueue, event)
end

local function applyBridgeVerdicts(body)
	local ok, decoded = pcall(function()
		return HttpService:JSONDecode(body)
	end)
	if not ok or type(decoded) ~= "table" or type(decoded.verdicts) ~= "table" then
		return
	end

	for _, verdict in ipairs(decoded.verdicts) do
		local player = Players:GetPlayerByUserId(verdict.player_id)
		warn(string.format(
			"[Anti-Cheat][Bridge] %s: %s (%s) - strikes %s",
			player and player.Name or tostring(verdict.player_id),
			tostring(verdict.action),
			tostring(verdict.reason),
			tostring(verdict.strikes)
		))

		if player and not Config.DryRun then
			if verdict.action == "kick" and Config.Bridge.ApplyKicks then
				player:Kick("Kicked by anti-cheat.")
			elseif verdict.action == "quarantine" and Config.Bridge.ApplyQuarantine and Config.Quarantine.Enabled then
				local state = states[player]
				if state and not state.quarantineUntil then
					-- `until` is a Lua keyword, so it has to be read with brackets.
					local remaining = (tonumber(verdict["until"]) or 0) - workspace:GetServerTimeNow()
					if remaining > 0 then
						startQuarantine(player, state, math.min(remaining, Config.Quarantine.Duration * 2))
					end
				end
			end
		end
	end
end

local function startBridge()
	if not Config.Bridge.Enabled then
		return
	end

	-- Secrets only exist on live servers (not local playtests) and can only be
	-- used in headers/URLs, never in the request body.
	local okSecret, secret = pcall(function()
		return HttpService:GetSecret(Config.Bridge.SecretName)
	end)
	if not okSecret then
		warn("[Anti-Cheat] Bridge disabled: secret '" .. Config.Bridge.SecretName
			.. "' is unavailable (secrets don't work in local playtests).")
		Config.Bridge.Enabled = false
		eventQueue = {}
		return
	end

	task.spawn(function()
		local failures = 0
		while true do
			-- Back off while the service is failing, up to 6x the normal interval.
			task.wait(Config.Bridge.FlushInterval * (1 + math.min(failures, 5)))

			if #eventQueue > 0 then
				local batch = eventQueue
				eventQueue = {}

				local ok, response = pcall(function()
					return HttpService:RequestAsync({
						Url = Config.Bridge.Url .. "/v1/events",
						Method = "POST",
						Headers = {
							["Content-Type"] = "application/json",
							["x-api-key"] = secret,
						},
						Body = HttpService:JSONEncode({
							server_id = game.JobId,
							events = batch,
						}),
					})
				end)

				if ok and response.Success then
					failures = 0
					applyBridgeVerdicts(response.Body)
				else
					failures += 1
					-- The batch is dropped on purpose: the local checks are the
					-- source of truth, so a failed upload loses nothing critical.
					if failures == 1 or failures % 10 == 0 then
						warn("[Anti-Cheat] Bridge upload failed ("
							.. tostring(ok and response.StatusCode or response) .. ")")
					end
				end
			end
		end
	end)
end

-- ---------------------------------------------------------------------------
-- Strikes
-- ---------------------------------------------------------------------------
local function registerViolation(player, state, kind, detail)
	local now = os.clock()
	table.insert(state.strikes, { time = now, weight = StrikeWeights[kind] })

	local total = 0
	local kept = {}
	for _, strike in ipairs(state.strikes) do
		if now - strike.time <= Config.StrikeWindow then
			table.insert(kept, strike)
			total += strike.weight
		end
	end
	state.strikes = kept

	warn(string.format(
		"[Anti-Cheat] %s flagged: %s (%s) - strikes %d/%d",
		player.Name, kind, detail, total, Config.KickThreshold
	))

	if total >= Config.KickThreshold then
		if Config.DryRun then
			warn(string.format("[Anti-Cheat] DRY RUN: would kick %s", player.Name))
		else
			player:Kick("Kicked by anti-cheat (" .. kind .. ").")
		end
		state.strikes = {}
	elseif Config.Quarantine.Enabled
		and total >= Config.Quarantine.Threshold
		and not state.quarantineUntil then
		startQuarantine(player, state, Config.Quarantine.Duration)
	end
end

-- ---------------------------------------------------------------------------
-- Movement checks (speed + teleport)
-- ---------------------------------------------------------------------------
local function checkMovement(player, state, now)
	local character = player.Character
	local root = character and character:FindFirstChild("HumanoidRootPart")
	local humanoid = character and character:FindFirstChildOfClass("Humanoid")
	if not root or not humanoid or humanoid.Health <= 0 then
		state.lastPos = nil
		state.lastTime = nil
		return
	end

	local pos = root.Position

	queueEvent({
		type = "movement",
		player_id = player.UserId,
		time = workspace:GetServerTimeNow(),
		position = { pos.X, pos.Y, pos.Z },
		seated = humanoid.SeatPart ~= nil,
	})

	local lastPos, lastTime = state.lastPos, state.lastTime
	state.lastPos, state.lastTime = pos, now

	if now < state.graceUntil or not lastPos or not lastTime then
		return
	end

	local dt = now - lastTime
	if dt > Config.MaxSampleGap then
		return -- lag spike: new baseline, no judgement
	end

	-- Teleport first, so one jump isn't also counted as speed.
	local distance = (pos - lastPos).Magnitude
	if distance > Config.TeleportDistanceLimit then
		registerViolation(player, state, "Teleport", string.format("%.1f studs", distance))
		return
	end

	-- Vehicles and seats move faster than walking.
	if humanoid.SeatPart then
		return
	end

	-- Horizontal only, so falling isn't mistaken for speed.
	local flat = Vector3.new(pos.X - lastPos.X, 0, pos.Z - lastPos.Z).Magnitude
	local speed = flat / dt
	if speed > Config.SpeedLimit * (1 + Config.SpeedTolerance) then
		registerViolation(player, state, "Speed", string.format("%.1f studs/s", speed))
	end
end

local accumulator = 0
RunService.Heartbeat:Connect(function(dt)
	accumulator += dt
	if accumulator < Config.SampleInterval then
		return
	end
	accumulator = 0

	local now = os.clock()
	for player, state in pairs(states) do
		-- Nothing is judged while a player is quarantined.
		if not updateQuarantine(player, state, now) then
			checkMovement(player, state, now)
		end
	end
end)

-- ---------------------------------------------------------------------------
-- Shot checks (rapid fire + aimbot)
-- ---------------------------------------------------------------------------

-- The SERVER decides whether the shot hit. Never trust a client's "I hit X".
local function serverVerifiedHit(player, direction)
	local character = player.Character
	local head = character and character:FindFirstChild("Head")
	if not character or not head then
		return false
	end

	local params = RaycastParams.new()
	params.FilterType = Enum.RaycastFilterType.Exclude
	params.FilterDescendantsInstances = { character }

	local result = workspace:Raycast(head.Position, direction.Unit * Config.MaxShotRange, params)
	if not result then
		return false
	end

	local model = result.Instance:FindFirstAncestorOfClass("Model")
	local targetHumanoid = model and model:FindFirstChildOfClass("Humanoid")
	return targetHumanoid ~= nil and targetHumanoid.Health > 0
end

local function onShot(player, weapon, direction)
	-- Validate everything the client sent.
	if typeof(weapon) ~= "string" or #weapon > 50 then
		return
	end
	if typeof(direction) ~= "Vector3" then
		return
	end
	local magnitude = direction.Magnitude
	if magnitude ~= magnitude or magnitude < 0.01 or magnitude == math.huge then
		return -- NaN, zero, or infinite
	end

	local state = states[player]
	if not state then
		return
	end

	local now = os.clock()
	if updateQuarantine(player, state, now) then
		return -- nothing is judged while quarantined
	end

	-- Unknown weapon names share one bucket, so spamming made-up names can't
	-- be used to dodge the rapid-fire check.
	local bucket = Config.WeaponShotIntervals[weapon] and weapon or "_default"
	local minInterval = Config.WeaponShotIntervals[weapon] or Config.DefaultShotInterval
	local last = state.lastShot[bucket]
	state.lastShot[bucket] = now

	-- Record the verified result for the accuracy window.
	local hit = serverVerifiedHit(player, direction)
	table.insert(state.recentShots, hit)
	while #state.recentShots > Config.AimWindow do
		table.remove(state.recentShots, 1)
	end

	queueEvent({
		type = "shot",
		player_id = player.UserId,
		time = workspace:GetServerTimeNow(),
		weapon = bucket,
		hit = hit,
	})

	-- Rapid fire.
	if last then
		local interval = now - last
		if interval < minInterval * Config.ShotIntervalTolerance then
			registerViolation(player, state, "RapidFire",
				string.format("%s, %.3fs between shots", bucket, interval))
			return
		end
	end

	-- Aimbot-like accuracy.
	local total = #state.recentShots
	if total >= Config.AimMinShots then
		local hits = 0
		for _, wasHit in ipairs(state.recentShots) do
			if wasHit then
				hits += 1
			end
		end
		local accuracy = hits / total
		if accuracy > Config.AimAccuracyThreshold then
			state.recentShots = {} -- one streak shouldn't be punished on every shot
			registerViolation(player, state, "Aimbot", string.format("%.1f%% accuracy", accuracy * 100))
		end
	end
end

task.spawn(function()
	local shotEvent = ReplicatedStorage:WaitForChild("ShotFired", 10)
	if shotEvent and shotEvent:IsA("RemoteEvent") then
		shotEvent.OnServerEvent:Connect(onShot)
	else
		print("[Anti-Cheat] No 'ShotFired' RemoteEvent (fine: this game's hits are checked by HitValidator instead).")
	end
end)

-- ---------------------------------------------------------------------------
-- Authorized teleports
-- ---------------------------------------------------------------------------
local graceEvent = Instance.new("BindableEvent")
graceEvent.Name = "AntiCheatGrace"
graceEvent.Parent = ServerStorage

graceEvent.Event:Connect(function(player, seconds)
	if typeof(player) ~= "Instance" or not player:IsA("Player") then
		return
	end
	local state = states[player]
	if state then
		resetBaseline(state, typeof(seconds) == "number" and seconds or nil)
		queueEvent({
			type = "authorized_teleport",
			player_id = player.UserId,
			time = workspace:GetServerTimeNow(),
		})
	end
end)

-- ---------------------------------------------------------------------------
-- Reports from other server scripts (HitValidator)
-- ---------------------------------------------------------------------------
local reportEvent = Instance.new("BindableEvent")
reportEvent.Name = "AntiCheatReport"
reportEvent.Parent = ServerStorage

reportEvent.Event:Connect(function(player, kind, detail)
	if typeof(player) ~= "Instance" or not player:IsA("Player") then
		return
	end
	if typeof(kind) ~= "string" or not StrikeWeights[kind] then
		return
	end
	local state = states[player]
	if not state then
		return
	end
	if updateQuarantine(player, state, os.clock()) then
		return -- nothing is judged while quarantined
	end
	registerViolation(player, state, kind, typeof(detail) == "string" and detail or "reported")
end)

-- ---------------------------------------------------------------------------
-- Player lifecycle
-- ---------------------------------------------------------------------------
local function onPlayerAdded(player)
	local state = newState()
	states[player] = state
	resetBaseline(state) -- grace period on join
	queueEvent({ type = "respawn", player_id = player.UserId, time = workspace:GetServerTimeNow() })

	player.CharacterAdded:Connect(function()
		local current = states[player]
		if current then
			resetBaseline(current) -- grace period on every respawn
			queueEvent({ type = "respawn", player_id = player.UserId, time = workspace:GetServerTimeNow() })
		end
	end)
end

Players.PlayerAdded:Connect(onPlayerAdded)

Players.PlayerRemoving:Connect(function(player)
	states[player] = nil
	queueEvent({ type = "leave", player_id = player.UserId })
end)

-- Players already in the game (Studio testing).
for _, player in ipairs(Players:GetPlayers()) do
	onPlayerAdded(player)
end

-- Quarantine needs instance streaming to do anything.
if Config.Quarantine.Enabled and not workspace.StreamingEnabled then
	warn("[Anti-Cheat] Quarantine disabled: Workspace.StreamingEnabled is off.")
	Config.Quarantine.Enabled = false
end

startBridge()

print(string.format(
	"[Anti-Cheat] Loaded successfully%s%s%s.",
	Config.DryRun and " (DRY RUN: no punishments)" or "",
	Config.Quarantine.Enabled and " (quarantine on)" or "",
	Config.Bridge.Enabled and " (bridge on)" or ""
))
