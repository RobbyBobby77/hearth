use super::*;

const MOD_ID: Uuid = uuid::uuid!("a1a3cc2f-3ab3-4aa4-814a-1bbdb38ff9a1");
const DEP_ID: Uuid = uuid::uuid!("84da2e5e-2a32-4315-8718-777cb7b3a11a");

fn meta(id: Uuid, name: &str, dependencies: &str) -> String {
    format!(
        r#"<save><region id="Config"><node id="root"><children>
        <node id="ModuleInfo">
            <attribute id="UUID" type="guid" value="{id}"/>
            <attribute id="Name" type="LSString" value="{name}"/>
            <attribute id="Folder" type="LSString" value="Test_{id}"/>
            <attribute id="Version" type="int32" value="268435457"/>
        </node>
        <node id="Dependencies"><children>{dependencies}</children></node>
        </children></node></region></save>"#
    )
}

fn package(path: &Path, metadata: &str, extender: bool) {
    let compressed = lz4_flex::block::compress(metadata.as_bytes());
    let mut payload = [0; 40].to_vec();
    payload[..4].copy_from_slice(b"LSPK");
    payload[4..8].copy_from_slice(&18u32.to_le_bytes());
    let index = payload.len() + compressed.len();
    payload[8..16].copy_from_slice(&(index as u64).to_le_bytes());
    payload[38..40].copy_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(&compressed);
    let mut entries = vec![0; 272];
    let path_bytes = b"Mods/Test/meta.lsx";
    entries[..path_bytes.len()].copy_from_slice(path_bytes);
    entries[256..260].copy_from_slice(&40u32.to_le_bytes());
    entries[263] = 0x12; // LZ4 block
    entries[264..268].copy_from_slice(&(compressed.len() as u32).to_le_bytes());
    entries[268..272].copy_from_slice(&(metadata.len() as u32).to_le_bytes());
    if extender {
        entries.resize(544, 0);
        let name = b"Mods/Test/ScriptExtender/Lua/BootstrapServer.lua";
        entries[272..272 + name.len()].copy_from_slice(name);
    }
    let packed = lz4_flex::block::compress(&entries);
    payload.extend_from_slice(&((entries.len() / 272) as u32).to_le_bytes());
    payload.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    payload.extend_from_slice(&packed);
    fs::write(path, payload).unwrap();
}

#[test]
fn reads_v18_metadata_and_clears_a_missing_dependency_when_it_is_enabled() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("Mods");
    fs::create_dir(&directory).unwrap();
    let archive = directory.join("Mod.pak");
    let depends = format!(r#"<node id="ModuleShortDesc">
        <attribute id="UUID" type="guid" value="{DEP_ID}"/>
        <attribute id="Name" type="LSString" value="Required Mod"/>
        </node>"#);
    package(&archive, &meta(MOD_ID, "Mod &amp; Expansion", &depends), true);
    let parsed = Package::read(&archive).unwrap();
    assert_eq!(parsed.modules[0].name, "Mod & Expansion");
    assert_eq!(parsed.modules[0].version, "36028797018963969");
    let path = temp.path().join("PlayerProfiles/Public/modsettings.lsx");
    let mut order = LoadOrder::read(&path).unwrap();
    let mut inventory = Inventory::scan(&directory).unwrap();
    assert!(order.sync(&inventory, &HashSet::new(), &HashSet::from([MOD_ID])));
    assert_eq!(inventory.entries(&order)[0].missing_dependencies, ["Required Mod"]);
    assert_eq!(inventory.problems(&order, false).iter().map(|p| p.code).collect::<Vec<_>>(),
        ["bg3-missing-dependency", "bg3-extender-missing"]);
    package(&directory.join("Required.pak"), &meta(DEP_ID, "Required Mod", ""), false);
    inventory = Inventory::scan(&directory).unwrap();
    order.set_active(&inventory, &DEP_ID.to_string(), true).unwrap();
    order.set_order(&inventory, &[DEP_ID.to_string(), MOD_ID.to_string()]).unwrap();
    order.save(&path).unwrap();
    let order = LoadOrder::read(&path).unwrap();
    assert!(inventory.problems(&order, true).is_empty());
    assert_eq!(inventory.entries(&order).iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
        ["Required Mod", "Mod & Expansion"]);
    assert!(fs::read_to_string(&path).unwrap().contains("GustavX"));
}

#[test]
fn sync_preserves_an_unmanaged_legacy_module_and_unknown_profile_regions() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("modsettings.lsx");
    let mods = temp.path().join("Mods");
    fs::create_dir(&mods).unwrap();
    let archive = mods.join("Mod.pak");
    package(&archive, &meta(MOD_ID, "Installed by Hearth", ""), false);
    let legacy = format!(r#"<save><version major="4" minor="7"/>
        <region id="OtherSettings"><node id="KeepThis"/></region>
        <region id="ModuleSettings"><node id="root"><children>
        <node id="ModOrder"><children/></node>
        <node id="Mods"><children><node id="ModuleShortDesc">
        <attribute id="Name" type="LSString" value="Installed in game"/>
        <attribute id="UUID" type="guid" value="{DEP_ID}"/>
        </node></children></node></children></node></region></save>"#);
    fs::write(&path, &legacy).unwrap();
    let mut order = LoadOrder::read(&path).unwrap();
    assert!(order.sync(&Inventory::scan(&mods).unwrap(), &HashSet::new(), &HashSet::from([MOD_ID])));
    order.save(&path).unwrap();
    fs::remove_file(archive).unwrap();
    let mut order = LoadOrder::read(&path).unwrap();
    assert!(order.sync(&Inventory::scan(&mods).unwrap(), &HashSet::from([MOD_ID]), &HashSet::new()));
    order.save(&path).unwrap();
    let written = fs::read_to_string(path).unwrap();
    assert!(written.contains("KeepThis") && written.contains("Installed in game") && written.contains("ModOrder"));
    assert!(!written.contains(&MOD_ID.to_string()));
}

#[test]
fn an_updated_package_refreshes_its_version_and_md5_in_place() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("modsettings.lsx");
    let mods = temp.path().join("Mods");
    fs::create_dir(&mods).unwrap();
    package(&mods.join("Required.pak"), &meta(DEP_ID, "Required Mod", ""), false);
    package(&mods.join("Mod.pak"), &meta(MOD_ID, "Updated Mod", ""), false);
    let managed = HashSet::from([DEP_ID, MOD_ID]);
    let mut order = LoadOrder::read(&path).unwrap();
    assert!(order.sync(&Inventory::scan(&mods).unwrap(), &HashSet::new(), &managed));
    order.set_order(&Inventory::scan(&mods).unwrap(), &[MOD_ID.to_string(), DEP_ID.to_string()]).unwrap();
    order.save(&path).unwrap();
    let old = fs::read_to_string(&path).unwrap();
    assert_eq!(old.matches("36028797018963969").count(), 2);

    // Version 1.0.0.2 with an MD5, the same UUID and folder.
    let updated = meta(MOD_ID, "Updated Mod", "")
        .replace("268435457", "268435458")
        .replace(r#"<attribute id="Folder""#, r#"<attribute id="MD5" type="LSString" value="0123456789abcdef"/><attribute id="Folder""#);
    package(&mods.join("Mod.pak"), &updated, false);
    let inventory = Inventory::scan(&mods).unwrap();
    let mut order = LoadOrder::read(&path).unwrap();
    assert!(order.sync(&inventory, &managed, &managed));
    order.save(&path).unwrap();
    let written = fs::read_to_string(&path).unwrap();
    assert!(written.contains("36028797018963970") && written.contains("0123456789abcdef"), "{written}");
    assert_eq!(written.matches("36028797018963969").count(), 1, "only Required Mod keeps 1.0.0.1: {written}");
    let order = LoadOrder::read(&path).unwrap();
    assert_eq!(inventory.entries(&order).iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
        ["Updated Mod", "Required Mod"]);
    let mut order = LoadOrder::read(&path).unwrap();
    assert!(!order.sync(&inventory, &managed, &managed), "nothing changed on the second sync");
}

#[test]
fn duplicate_and_unreadable_packages_do_not_replace_the_order() {
    let temp = tempfile::tempdir().unwrap();
    package(&temp.path().join("One.pak"), &meta(MOD_ID, "First", ""), false);
    package(&temp.path().join("Two.pak"), &meta(MOD_ID, "Second", ""), false);
    fs::write(temp.path().join("Broken.pak"), b"LSPK").unwrap();
    let order = LoadOrder::read(&temp.path().join("modsettings.lsx")).unwrap();
    let inventory = Inventory::scan(temp.path()).unwrap();
    assert!(inventory.entries(&order).is_empty());
    assert_eq!(inventory.problems(&order, true).len(), 3);
}
