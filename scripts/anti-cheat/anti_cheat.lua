--[[
	ArcHive Inc - Server-side Anti-Cheat (v2)
	Detects speed hacking, teleports, rapid fire, and aimbot-like accuracy.
	Place this Script in ServerScriptService.

	What changed from v1:
	  * Speed is measured horizontally, so falling is no longer flagged.
	  * One sampling loop for all players (every SampleInterval seconds).
	  * Grace period after joining/respawning, plus a hook for your own teleports.
	  * Strike system: violations add strikes that expire; a kick needs several.
	  * Hits are verified by a SERVER raycast, not trusted from the client.
	  * Per-weapon fire rates, with tolerance for network jitter.
	  * DryRun mode: log only, never kick. Leave it on until you've tuned the numbers.

	Client contract (changed!):
	  ReplicatedStorage.ShotFired:FireServer(weaponName: string, direction: Vector3)
	  `direction` is the aim direction from the player's head.

	Authorized teleports (checkpoints, portals, etc.). Before moving a player from
	another server script, tell the anti-cheat:
	  game.ServerStorage.AntiCheatGrace:Fire(player, 3)  -- 3 seconds of leniency
]]

local Players = game:GetService("Players")
local RunService = game:GetService("RunService")
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local ServerStorage = game:GetService("ServerStorage")

-- ---------------------------------------------------------------------------
-- Configuration
-- ---------------------------------------------------------------------------
local Config = {
	DryRun = true,                  -- true = log only, never kick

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
}

local StrikeWeights = {
	Speed = 1,
	RapidFire = 1,
	Teleport = 2,
	Aimbot = 2,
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
	}
end

local function resetBaseline(state, grace)
	state.lastPos = nil
	state.lastTime = nil
	state.graceUntil = os.clock() + (grace or Config.GracePeriod)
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
		checkMovement(player, state, now)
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
		warn("[Anti-Cheat] RemoteEvent 'ShotFired' not found in ReplicatedStorage. Rapid fire & aimbot checks disabled.")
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
	end
end)

-- ---------------------------------------------------------------------------
-- Player lifecycle
-- ---------------------------------------------------------------------------
local function onPlayerAdded(player)
	local state = newState()
	states[player] = state
	resetBaseline(state) -- grace period on join

	player.CharacterAdded:Connect(function()
		local current = states[player]
		if current then
			resetBaseline(current) -- grace period on every respawn
		end
	end)
end

Players.PlayerAdded:Connect(onPlayerAdded)

Players.PlayerRemoving:Connect(function(player)
	states[player] = nil
end)

-- Players already in the game (Studio testing).
for _, player in ipairs(Players:GetPlayers()) do
	onPlayerAdded(player)
end

print(string.format("[Anti-Cheat] Loaded successfully%s.", Config.DryRun and " (DRY RUN: no kicks)" or ""))
