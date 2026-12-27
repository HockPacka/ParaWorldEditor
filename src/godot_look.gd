extends SceneTree
## Turns the scenes of a Godot project into small GLB pictures of themselves for
## the ParaWorld Editor. Reads the project, writes only into the folder given.
##   godot --headless --path <project> --script <this> -- <folder>
## <folder>/known.txt holds what is up to date: fingerprint<TAB>path.

const EDGE := 512
const MOST_NODES := 1500
const MOST_VERTICES := 1500000

var folder := ""
var first := {}
var prints := {}
var needs := {}
var materials := {}
var pictures := {}


func _initialize() -> void:
	_run.call_deferred()


func _run() -> void:
	folder = OS.get_cmdline_user_args()[0]
	var known := {}
	for line in FileAccess.get_file_as_string(folder.path_join("known.txt")).split("\n", false):
		var at := line.find("\t")
		known[line.substr(at + 1)] = line.substr(0, at)
	# Scenes that stand on the open map, one path per line: they come first.
	for line in FileAccess.get_file_as_string(folder.path_join("first.txt")).split("\n", false): first[line] = true
	var found: PackedStringArray = []
	_list("res://", found)
	found = _without_wrapped(found)
	var todo: PackedStringArray = []
	for path in found:
		if known.get(path, "") == _fingerprint(path): _say("KEEP", {path = path})
		else: todo.append(path)
	todo = PackedStringArray(Array(todo).filter(func(p): return first.has(p)) + Array(todo).filter(func(p): return not first.has(p)))
	_say("COUNT", {count = todo.size()})
	for i in todo.size():
		if i % 25 == 0:
			materials.clear()
			pictures.clear()
		_say("START", {path = todo[i], print = _fingerprint(todo[i])})
		_say("DONE", _look(todo[i]))
	_say("END", {})
	quit()


func _say(what: String, about: Dictionary) -> void:
	print("PARALOOK ", what, " ", JSON.stringify(about))


func _list(at: String, into: PackedStringArray) -> void:
	if FileAccess.file_exists(at.path_join(".gdignore")): return
	for file in DirAccess.get_files_at(at):
		if file.get_extension().to_lower() in ["tscn", "scn", "glb", "gltf"]: into.append(at.path_join(file))
	for sub in DirAccess.get_directories_at(at):
		if not sub.begins_with(".") and not (at == "res://" and sub in ["addons", "node_modules"]):
			_list(at.path_join(sub), into)


func _needs(path: String) -> PackedStringArray:
	if not needs.has(path):
		var list: PackedStringArray = []
		for need in ResourceLoader.get_dependencies(path):
			# "uid://...::type::path" or only a path.
			var file := need.get_slice("::", need.get_slice_count("::") - 1)
			if need.begins_with("uid://"):
				var id := ResourceUID.text_to_id(need.get_slice("::", 0))
				if ResourceUID.has_id(id): file = ResourceUID.get_id_path(id)
			if file.begins_with("res://"): list.append(file)
		needs[path] = list
	return needs[path]


## A scene that only wraps one model stands for it.
func _without_wrapped(found: PackedStringArray) -> PackedStringArray:
	var wrapped := {}
	for path in found:
		if path.get_extension().to_lower() in ["tscn", "scn"]:
			var models := Array(_needs(path)).filter(func(p): return p.get_extension().to_lower() in ["glb", "gltf", "tscn", "scn"])
			if models.size() == 1 and models[0].get_extension().to_lower() in ["glb", "gltf"]: wrapped[models[0]] = true
	return PackedStringArray(Array(found).filter(func(p): return first.has(p) or not wrapped.has(p)))


## Changes when the scene or anything it is made of does.
func _fingerprint(path: String) -> String:
	if not prints.has(path):
		var seen := {}
		var open := [path]
		while open.size():
			var file: String = open.pop_back()
			if seen.has(file): continue
			seen[file] = FileAccess.get_modified_time(file)
			open.append_array(_needs(file))
		var names := seen.keys()
		names.sort()
		# The number goes up when looks are made differently.
		var text := "2"
		for file in names: text += "%s %d\n" % [file, seen[file]]
		prints[path] = text.md5_text()
	return prints[path]


func _look(path: String) -> Dictionary:
	var info := {path = path, state = "ready", file = "", uid = "", low = [0, 0, 0], high = [0, 0, 0], lights = 0, effects = 0, solid = false}
	var id := ResourceLoader.get_resource_uid(path)
	if id != -1: info.uid = ResourceUID.id_to_text(id)
	var scene := load(path) as PackedScene
	if scene == null:
		info.state = "cannot be loaded"
		return info
	var state := scene.get_state()
	if state.get_node_count() == 0:
		info.state = "empty"
		return info
	if state.get_node_count() > MOST_NODES:
		info.state = "map"
		return info
	for i in state.get_node_count():
		if state.get_node_type(i) == &"Terrain3D":
			info.state = "map"
			return info
	var node := scene.instantiate()
	if not node is Node3D:
		info.state = "flat"
		node.free()
		return info
	var root := Node3D.new()
	root.name = "Look"
	var count := {vertices = 0, box = AABB(), any = false}
	_walk(node, Transform3D(), root, info, count, true)
	node.free()
	if count.vertices > MOST_VERTICES: info.state = "map"
	elif not count.any: info.state = "effect" if info.effects or info.lights else "nothing"
	else:
		info.low = [count.box.position.x, count.box.position.y, count.box.position.z]
		info.high = [count.box.end.x, count.box.end.y, count.box.end.z]
		info.file = path.md5_text() + ".glb"
		var document := GLTFDocument.new()
		var gltf := GLTFState.new()
		var error := document.append_from_scene(root, gltf)
		if error == OK: error = document.write_to_filesystem(gltf, folder.path_join(info.file))
		if error != OK: info.state = "cannot be written (%s)" % error_string(error)
	root.free()
	return info


func _walk(node: Node, at: Transform3D, into: Node3D, info: Dictionary, count: Dictionary, first: bool) -> void:
	if node is Node3D:
		if not node.visible: return
		# Where the scene itself stands says nothing; it is placed by its root.
		if not first: at = node.transform if node.top_level else at * node.transform
	if node is CollisionShape3D or node is CollisionPolygon3D: info.solid = true
	elif node is Light3D: info.lights += 1
	elif node is GPUParticles3D or node is CPUParticles3D or node is FogVolume or node is Decal: info.effects += 1
	elif node is MultiMeshInstance3D and node.multimesh and node.multimesh.mesh:
		var many: MultiMesh = node.multimesh
		var number := many.instance_count if many.visible_instance_count < 0 else many.visible_instance_count
		if many.transform_format == MultiMesh.TRANSFORM_3D:
			for i in mini(number, 2000): _add(many.mesh, node, at * many.get_instance_transform(i), into, count)
	elif node is MeshInstance3D and node.mesh: _add(node.mesh, node, at, into, count)
	for child in node.get_children(): _walk(child, at, into, info, count, false)


func _add(mesh: Mesh, node: GeometryInstance3D, at: Transform3D, into: Node3D, count: Dictionary) -> void:
	if count.vertices > MOST_VERTICES: return
	if node.cast_shadow == GeometryInstance3D.SHADOW_CASTING_SETTING_SHADOWS_ONLY: return
	var plain := ArrayMesh.new()
	for s in mesh.get_surface_count():
		if mesh is ArrayMesh and mesh.surface_get_primitive_type(s) != Mesh.PRIMITIVE_TRIANGLES: continue
		var arrays := mesh.surface_get_arrays(s)
		if arrays.is_empty() or arrays[Mesh.ARRAY_VERTEX] == null: continue
		for k in range(Mesh.ARRAY_CUSTOM0, Mesh.ARRAY_WEIGHTS + 1): arrays[k] = null
		count.vertices += arrays[Mesh.ARRAY_VERTEX].size()
		var material: Material = node.material_override
		if material == null and node is MeshInstance3D: material = node.get_surface_override_material(s)
		if material == null: material = mesh.surface_get_material(s)
		var look := _plain(material)
		# Colours that are data for a shader must not tint the look.
		if not (look is BaseMaterial3D and look.vertex_color_use_as_albedo): arrays[Mesh.ARRAY_COLOR] = null
		if look and look.has_meta("alike"): _double(arrays)
		plain.add_surface_from_arrays(Mesh.PRIMITIVE_TRIANGLES, arrays)
		plain.surface_set_material(plain.get_surface_count() - 1, look)
	if plain.get_surface_count() == 0: return
	var copy := MeshInstance3D.new()
	copy.mesh = plain
	copy.transform = at
	into.add_child(copy)
	copy.owner = into
	var box := at * plain.get_aabb()
	count.box = count.box.merge(box) if count.any else box
	count.any = true


## Cards of plants that are lit the same from both sides: glTF would turn the normal of the
## back over and make it black, so every triangle is written once more for the other side.
func _double(arrays: Array) -> void:
	var index: PackedInt32Array = arrays[Mesh.ARRAY_INDEX] if arrays[Mesh.ARRAY_INDEX] != null else PackedInt32Array(range(arrays[Mesh.ARRAY_VERTEX].size()))
	var back := index.duplicate()
	back.reverse()
	index.append_array(back)
	arrays[Mesh.ARRAY_INDEX] = index


func _picture(texture: Texture2D) -> Texture2D:
	if texture == null: return null
	if pictures.has(texture): return pictures[texture]
	var made: Texture2D = null
	var image := texture.get_image()
	if image and not image.is_empty():
		image = image.duplicate()
		if not image.is_compressed() or image.decompress() == OK:
			image.clear_mipmaps()
			var edge := maxi(image.get_width(), image.get_height())
			# Plants share one large picture: each of them needs its share of it.
			var most := EDGE * 2 if image.detect_alpha() != Image.ALPHA_NONE else EDGE
			if edge > most:
				image.resize(maxi(1, image.get_width() * most / edge), maxi(1, image.get_height() * most / edge), Image.INTERPOLATE_LANCZOS)
			made = ImageTexture.create_from_image(image)
	pictures[texture] = made
	return made


## The look of a material as far as glTF can tell it. A shader is guessed from its parameters.
func _plain(material: Material) -> Material:
	if material == null: return null
	if materials.has(material): return materials[material]
	var made := StandardMaterial3D.new()
	if material is BaseMaterial3D:
		made.albedo_color = material.albedo_color
		made.albedo_texture = _picture(material.albedo_texture)
		made.vertex_color_use_as_albedo = material.vertex_color_use_as_albedo
		if material.normal_enabled and material.normal_texture:
			made.normal_enabled = true
			made.normal_texture = _picture(material.normal_texture)
		made.metallic = material.metallic
		made.roughness = material.roughness
		made.transparency = material.transparency
		made.alpha_scissor_threshold = material.alpha_scissor_threshold
		made.cull_mode = material.cull_mode
		made.uv1_scale = material.uv1_scale
		made.uv1_offset = material.uv1_offset
		if material.emission_enabled:
			made.emission_enabled = true
			# The colour of a glow is often in its picture; without it the whole model would turn white.
			var strength: float = minf(material.emission_energy_multiplier, 1.0)
			if material.emission_texture:
				made.emission_texture = _picture(material.emission_texture)
				made.emission_operator = BaseMaterial3D.EMISSION_OP_MULTIPLY
				made.emission = Color.WHITE * strength
			else: made.emission = material.emission * strength
	elif material is ShaderMaterial and material.shader:
		var best := 0
		var tint := 0
		for uniform in material.shader.get_shader_uniform_list():
			var name := String(uniform.name).to_lower()
			var value = material.get_shader_parameter(uniform.name)
			if value == null: value = RenderingServer.shader_get_parameter_default(material.shader.get_rid(), uniform.name)
			var fits := 0
			if name.contains("albedo"): fits = 4
			elif name.contains("diffuse") or name.contains("base_color") or name.contains("basecolor"): fits = 3
			elif name.contains("color") or name.contains("colour") or name.contains("base"): fits = 2
			if value is Texture2D:
				if name.contains("normal") and name.contains("texture") and not made.normal_enabled:
					made.normal_enabled = true
					made.normal_texture = _picture(value)
				if name.contains("normal") or name.contains("rough") or name.contains("noise") or name.contains("mask"): continue
				if maxi(fits, 1) > best:
					best = maxi(fits, 1)
					made.albedo_texture = _picture(value)
			elif value is Color and fits > tint:
				tint = fits
				made.albedo_color = Color(value.r, value.g, value.b)
		var code := RegEx.create_from_string("//[^\\n]*|/\\*[\\s\\S]*?\\*/").sub(material.shader.code, "", true)
		if code.contains("cull_disabled"): made.cull_mode = BaseMaterial3D.CULL_DISABLED
		if RegEx.create_from_string("!\\s*FRONT_FACING\\s*\\)\\s*NORMAL\\s*=\\s*-\\s*NORMAL").search(code) and (not code.contains("same_light_both_sides") or material.get_shader_parameter("same_light_both_sides") == true):
			made.cull_mode = BaseMaterial3D.CULL_BACK
			made.set_meta("alike", true)
		var cuts := RegEx.create_from_string("ALPHA_SCISSOR_THRESHOLD|\\bdiscard\\b|\\bALPHA\\s*=\\s*(?!1\\.0*\\s*;)")
		if made.albedo_texture and cuts.search(code) and made.albedo_texture.get_image().detect_alpha() != Image.ALPHA_NONE:
			made.transparency = BaseMaterial3D.TRANSPARENCY_ALPHA_SCISSOR
	materials[material] = made
	return made
