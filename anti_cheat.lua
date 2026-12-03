--[[
	ArcHive Inc - Server-side Anti-Cheat
	Basic detection for speed hacking, rapid fire, aimbot, and teleports.
	Place this in ServerScriptService.
]]

local Players = game:GetService("Players")
local RunService = game:GetService("RunService")

-- Configuration
local SpeedLimit = 50                    -- Maximum allowed studs/second
local RapidFireLimit = 0.1               -- Minimum seconds between shots
local AimAccuracyThreshold = 0.95        -- Flag if accuracy exceeds this (after 10+ shots)
local TeleportDistanceLimit = 100        -- Max distance allowed in a single frame check

local playerData = {}

local function checkSpeed(player, character)
	if not character then return end
	local root = character:FindFirstChild("HumanoidRootPart")
	if not root then return end

	local data = playerData[player]
	local lastPos = data.lastPosition or root.Position
	local distance = (root.Position - lastPos).Magnitude
	local delta = RunService.Heartbeat:Wait()
	local speed = distance / math.max(delta, 0.001)

	if speed > SpeedLimit then
		warn(string.format("[Anti-Cheat] %s speed hacking detected (%.1f studs/s)", player.Name, speed))
		player:Kick("Speed hacking detected.")
		return
	end

	data.lastPosition = root.Position
end

local function checkRapidFire(player)
	local data = playerData[player]
	local currentTime = tick()
	local timeSinceLast = currentTime - (data.lastShotTime or 0)

	if timeSinceLast < RapidFireLimit then
		warn(string.format("[Anti-Cheat] %s rapid fire detected", player.Name))
		player:Kick("Rapid fire detected.")
		return
	end

	data.lastShotTime = currentTime
end

local function checkAimbot(player, hitTarget)
	local data = playerData[player]
	data.totalShots = (data.totalShots or 0) + 1

	if hitTarget then
		data.hits = (data.hits or 0) + 1
	end

	if data.totalShots > 10 then
		local accuracy = data.hits / data.totalShots
		if accuracy > AimAccuracyThreshold then
			warn(string.format("[Anti-Cheat] %s possible aimbot (accuracy: %.1f%%)", player.Name, accuracy * 100))
			player:Kick("Aimbot detected.")
		end
	end
end

local function checkTeleport(player, character)
	if not character then return end
	local root = character:FindFirstChild("HumanoidRootPart")
	if not root then return end

	local data = playerData[player]
	local lastPos = data.lastTeleportCheck or root.Position
	local distance = (root.Position - lastPos).Magnitude

	if distance > TeleportDistanceLimit then
		warn(string.format("[Anti-Cheat] %s teleport detected (%.1f studs)", player.Name, distance))
		player:Kick("Teleport hack detected.")
		return
	end

	data.lastTeleportCheck = root.Position
end

local function onPlayerJoin(player)
	playerData[player] = {
		lastShotTime = 0,
		totalShots = 0,
		hits = 0,
		lastPosition = nil,
		lastTeleportCheck = nil,
	}

	player.CharacterAdded:Connect(function(character)
		-- Heartbeat loop for continuous checks
		local connection
		connection = RunService.Heartbeat:Connect(function()
			if not player.Parent or not character.Parent then
				connection:Disconnect()
				return
			end
			checkSpeed(player, character)
			checkTeleport(player, character)
		end)
	end)
end

-- Listen for shots (requires a RemoteEvent named "ShotFired" in ReplicatedStorage)
local shotEvent = game.ReplicatedStorage:FindFirstChild("ShotFired")
if shotEvent and shotEvent:IsA("RemoteEvent") then
	shotEvent.OnServerEvent:Connect(function(player, hitTarget)
		checkRapidFire(player)
		checkAimbot(player, hitTarget)
	end)
else
	warn("[Anti-Cheat] RemoteEvent 'ShotFired' not found in ReplicatedStorage. Rapid fire & aimbot checks disabled.")
end

Players.PlayerAdded:Connect(onPlayerJoin)

-- Clean up when players leave
Players.PlayerRemoving:Connect(function(player)
	playerData[player] = nil
end)

-- Handle players already in the game (for Studio testing)
for _, player in ipairs(Players:GetPlayers()) do
	onPlayerJoin(player)
end

print("[Anti-Cheat] Loaded successfully.")
