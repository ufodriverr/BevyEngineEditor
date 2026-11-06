fn start() {
  this.frame = 0; this.j = 0;
  let a = Fn("spawn").call("sphere", vec3(2.0, 1.0, 0.0));
  a.set("Name", "SpawnedBall");
  a.set("Script", #{ path: "scripts/_test/dummy.rhai", params: [ #{ name: "dx", value: #{ Number: 0.5 } } ] });
  a.myvar = 42;
  send(a, "hello", 1);
  this.a = a;
  let p = Fn("spawn").call("prefabs/Dummy.scn.ron", vec3(-2.0, 0.0, 0.0));
  p.rotation = vec3(0.0, 90.0, 0.0);
  this.p = p;
  print(`spawned a=${a} p=${p}`);
}
fn update(dt) {
  this.frame += 1;
  if this.frame == 3 || this.frame == 60 {
    print(`frame ${this.frame}: a exists=${this.a.exists} p exists=${this.p.exists}`);
    let b = find("SpawnedBall");
    print(`find SpawnedBall -> ${b}`);
    if b != () { print(`ball myvar=${b.myvar} has=${b.has("myvar")}`); }
    for e in find_all("Dum") { print(`found ${e.name} id=${e.id} wpos=${e.world_position}`); }
    for e in find_all("prefabs") { print(`found ${e.name} id=${e.id}`); }
    if key_pressed("W") { print("W held"); }
  }
  if key_just_pressed("K") { print("K pressed (synthetic)"); }
  if key_pressed("J") { this.j += 1; }
}
