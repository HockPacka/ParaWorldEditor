//! File > New: create an editable native AREA in the separate ClientFiles workspace.
//! This is a ParaWorld-compatible test tile, not a registered retail map.
use bevy_egui::egui;
use std::{fs::{self,OpenOptions},io::Write,path::{Path,PathBuf}};
use wildstar_formats::area::{RawArea,builder::AreaBuilder,zone_write::CellAssign};
use wildstar_formats::zone::ZoneTileCoords;

#[derive(Debug,Clone)]
pub struct Options {
    pub map_name:String,
    pub tile_x:u8,
    pub tile_z:u8,
    /// How many tiles the map gets in X and Z (the given tile is the lower-left one).
    pub tiles_x:u8,
    pub tiles_z:u8,
    pub start_height:f32,
    pub world_layer_id:u32,
    pub map_folder:String,
    pub error:String,
    /// Name of a new zone for the whole map; empty makes none.
    pub zone_name:String,
    /// WorldZone made for `zone_name` (kept, so a retry does not make a second one).
    pub zone_id:Option<(String,u32)>,
    /// WorldSky for all cells, 0 = none.
    pub sky_id:u32,
    pub sky_filter:String,
}
/// Everstar Grove's open sky: a daylight sky that looks right on any new meadow.
const DEFAULT_SKY:u32=216;
impl Default for Options {
    fn default()->Self {
        let cwd=std::env::current_dir().unwrap_or_else(|_|PathBuf::from("."));
        let project=if cwd.file_name().and_then(|x|x.to_str())
            .is_some_and(|x|x.eq_ignore_ascii_case("ParaWorldEditor")){
            cwd.parent().unwrap_or(&cwd).to_path_buf()
        }else{cwd};
        Self{
            map_name:"ParaWorldTest".into(),
            tile_x:0x40,tile_z:0x40,tiles_x:1,tiles_z:1,start_height:0.0,world_layer_id:0,
            // Straight into the game folder, so the map is playable after the next save.
            map_folder:crate::debug_client::folder().map(|g|g.join("Map"))
                .unwrap_or_else(||project.join("ClientFiles").join("Map")).to_string_lossy().into_owned(),
            error:String::new(),
            zone_name:String::new(),zone_id:None,sky_id:DEFAULT_SKY,sky_filter:String::new(),
        }
    }
}
impl Options {
    pub fn validate(&self)->Result<(),String>{
        if self.map_name.is_empty() || self.map_name.len()>64 ||
           !self.map_name.bytes().all(|c|c.is_ascii_alphanumeric() || c==b'_' || c==b'-'){
            return Err("Map name: 1-64 letters, digits, underscore or hyphen (no paths).".into());
        }
        if !self.start_height.is_finite() ||
           !(-2048.0..=6143.875).contains(&self.start_height){
            return Err("Start height must be -2048..6143.875 metres.".into());
        }
        if self.map_folder.trim().is_empty(){return Err("Choose an output Map folder.".into());}
        Ok(())
    }
    pub fn destination(&self)->Result<PathBuf,String>{
        self.validate()?;
        let coords=ZoneTileCoords::new(self.tile_z,self.tile_x);
        let name=format!("{}.{}.area",self.map_name,coords.to_hex());
        Ok(Path::new(self.map_folder.trim()).join(&self.map_name).join(name))
    }
    /// Every tile of the grid, the lower-left one (the chosen tile) first.
    pub fn grid(&self)->Result<Vec<PathBuf>,String>{
        self.validate()?;
        if !(1..=16).contains(&self.tiles_x)||!(1..=16).contains(&self.tiles_z){
            return Err("Tiles: 1 to 16 in each direction.".into());
        }
        if self.tile_x as u32+self.tiles_x as u32>256||self.tile_z as u32+self.tiles_z as u32>256{
            return Err("The tile grid leaves the world (tile numbers go up to 255).".into());
        }
        let folder=Path::new(self.map_folder.trim()).join(&self.map_name);
        let mut paths=Vec::new();
        for dz in 0..self.tiles_z{
            for dx in 0..self.tiles_x{
                let coords=ZoneTileCoords::new(self.tile_z+dz,self.tile_x+dx);
                paths.push(folder.join(format!("{}.{}.area",self.map_name,coords.to_hex())));
            }
        }
        Ok(paths)
    }
    /// Create new only; existing game data and already-authored maps are never replaced.
    /// Returns all tiles; if one of them cannot be made, none of the new ones stay.
    pub fn create(&self)->Result<Vec<PathBuf>,String>{
        let paths=self.grid()?;
        if let Some(found)=paths.iter().find(|p|p.exists()){
            return Err(format!("AREA already exists: {}",found.display()));
        }
        let mut bytes=AreaBuilder::flat(self.start_height,self.world_layer_id).build()?;
        let zone=self.zone_id.as_ref().filter(|(name,_)|name==self.zone_name.trim()).map(|z|z.1);
        let sky=Some(self.sky_id).filter(|&s|s!=0);
        if zone.is_some()||sky.is_some(){
            let all:std::collections::BTreeMap<usize,CellAssign>=
                (0..256).map(|i|(i,CellAssign{zone,sky,..Default::default()})).collect();
            bytes=RawArea::from_bytes(bytes)?.with_zone_sky(&all)?;
        }
        let decoded=RawArea::from_bytes(bytes.clone())?;
        if decoded.cell_count()!=256{return Err("AREA must contain 256 height cells.".into());}
        let mut made:Vec<PathBuf>=Vec::new();
        for path in &paths{
            if let Err(error)=Self::write_one(path,&bytes){
                for done in &made{let _=fs::remove_file(done);}
                return Err(error);
            }
            made.push(path.clone());
        }
        Ok(paths)
    }
    fn write_one(path:&Path,bytes:&[u8])->Result<(),String>{
        let parent=path.parent().ok_or("Missing map folder")?;
        fs::create_dir_all(parent)
            .map_err(|e|format!("Cannot create {}: {e}",parent.display()))?;
        let mut file=OpenOptions::new().write(true).create_new(true).open(path)
            .map_err(|e|format!("Cannot create {}: {e}",path.display()))?;
        if let Err(err)=file.write_all(bytes).and_then(|_|file.sync_all()){
            drop(file); let _=fs::remove_file(path);
            return Err(format!("Cannot write AREA: {err}"));
        }
        drop(file);
        match RawArea::from_path(path){
            Ok(reloaded) if reloaded.cell_count()==256=>Ok(()),
            _=>{
                let _=fs::remove_file(path);
                Err("New AREA did not pass disk round-trip validation.".into())
            }
        }
    }
}

/// The tile to open (the middle one of the grid) and how many tiles were made.
pub fn show(ctx:&egui::Context,open:&mut bool,options:&mut Options,
    index:Option<&wildstar_formats::assets::AssetIndex>,zone_sky:&mut crate::zone_sky::ZoneSky)
    ->Option<(PathBuf,usize)>{
    if !*open{return None;}
    let mut visible=*open;
    let mut submit=false;
    let mut cancel=false;
    egui::Window::new("New AREA")
        .id(egui::Id::new("paraworld-new-area"))
        .collapsible(false).resizable(true)
        .default_size(egui::vec2(460.0,280.0))
        .open(&mut visible)
        .show(ctx,|ui|{
            ui.heading("Create editable terrain AREA");
            ui.label("512 x 512 metres; 16 x 16 native cells; 257 x 257 heights.");
            egui::Grid::new("paraworld-new-area-fields").num_columns(2)
                .spacing(egui::vec2(10.0,5.0)).show(ui,|ui|{
                    ui.label("Map name");ui.text_edit_singleline(&mut options.map_name);ui.end_row();
                    ui.label("Tile X / Z");
                    ui.horizontal(|ui|{
                        ui.add(egui::DragValue::new(&mut options.tile_x).range(0..=255));
                        ui.add(egui::DragValue::new(&mut options.tile_z).range(0..=255));
                    });ui.end_row();
                    ui.label("Tiles X / Z");
                    ui.horizontal(|ui|{
                        ui.add(egui::DragValue::new(&mut options.tiles_x).range(1..=16));
                        ui.add(egui::DragValue::new(&mut options.tiles_z).range(1..=16));
                        ui.label(format!("= {} tiles, {} x {} m",
                            options.tiles_x as u32*options.tiles_z as u32,
                            options.tiles_x as u32*512,options.tiles_z as u32*512));
                    });ui.end_row();
                    ui.label("Start height (m)");
                    ui.add(egui::DragValue::new(&mut options.start_height)
                        .speed(0.125).range(-2048.0..=6143.875));ui.end_row();
                    ui.label("WorldLayer ID");
                    ui.add(egui::DragValue::new(&mut options.world_layer_id).range(0..=u32::MAX));
                    ui.end_row();
                });
            ui.separator();
            ui.label(egui::RichText::new("Zone and sky").strong());
            ui.horizontal(|ui|{
                ui.label("Zone name");
                ui.add(egui::TextEdit::singleline(&mut options.zone_name)
                    .hint_text("empty: no zone").desired_width(220.0));
            });
            let skies:Vec<(u32,String)>=crate::zone_sky::sky_choices(zone_sky,index)
                .map(|s|s.map(|(id,name)|(id,name.to_string())).collect()).unwrap_or_default();
            let current=skies.iter().find(|s|s.0==options.sky_id).map(|s|s.1.clone());
            ui.horizontal(|ui|{
                ui.label("Sky");
                ui.label(match (options.sky_id,&current){
                    (0,_)=>"none".to_string(),
                    (id,Some(name))=>format!("{name} [{id}]"),
                    (id,None)=>format!("[{id}]"),
                });
                if options.sky_id!=0&&ui.small_button("none").clicked(){options.sky_id=0;}
            });
            if skies.is_empty(){
                ui.small("The sky list needs ClientData (Settings). Until then the default sky is used.");
            }else{
                ui.add(egui::TextEdit::singleline(&mut options.sky_filter).hint_text("Search sky"));
                let filter=options.sky_filter.trim().to_lowercase();
                let shown:Vec<&(u32,String)>=skies.iter()
                    .filter(|s|filter.is_empty()||s.1.to_lowercase().contains(&filter)).collect();
                egui::ScrollArea::vertical().max_height(110.0).id_salt("new-area-skies")
                    .show_rows(ui,ui.spacing().interact_size.y,shown.len(),|ui,rows|{
                        for (id,name) in shown[rows].iter().map(|s|(s.0,&s.1)){
                            if ui.selectable_label(options.sky_id==id,format!("{name} [{id}]")).clicked(){
                                options.sky_id=id;
                            }
                        }
                    });
            }
            ui.separator();
            ui.label("Output folder (the game folder's Map)");
            ui.horizontal(|ui|{
                ui.add(egui::TextEdit::singleline(&mut options.map_folder)
                    .desired_width((ui.available_width()-90.0).max(130.0)));
                if ui.button("Browse...").clicked(){
                    let mut picker=rfd::FileDialog::new()
                        .set_title("Choose ClientFiles/Map folder");
                    if Path::new(options.map_folder.trim()).is_dir(){
                        picker=picker.set_directory(options.map_folder.trim());
                    }
                    if let Some(dir)=picker.pick_folder(){
                        options.map_folder=dir.to_string_lossy().into_owned();
                    }
                }
            });
            match options.destination(){
                Ok(path)=>{ui.label(egui::RichText::new(format!("New: {}",path.display())).small());},
                Err(err)=>{ui.colored_label(egui::Color32::DARK_RED,err);},
            }
            if !options.error.is_empty(){
                ui.colored_label(egui::Color32::DARK_RED,&options.error);
            }
            ui.label(egui::RichText::new(
                "In the game folder the map becomes a world on the next save (World.tbl, server map). WorldLayer ID 0 is a plain grey ground."
            ).small());
            ui.horizontal(|ui|{
                if ui.button("Create AREA").clicked(){submit=true;}
                if ui.button("Cancel").clicked(){cancel=true;}
            });
        });
    *open=visible && !cancel;
    if submit {
        let made=prepare_zone(options,index);
        match made.and_then(|_|options.create()){
            Ok(paths)=>{
                *open=false;options.error.clear();
                let middle=(options.tiles_z as usize/2)*options.tiles_x as usize+options.tiles_x as usize/2;
                return Some((paths[middle].clone(),paths.len()));
            }
            Err(error)=>options.error=error,
        }
    }
    None
}
/// Check the grid first, then make the zone (a zone row must not be left behind by a map that fails).
pub(crate) fn prepare_zone(options:&mut Options,index:Option<&wildstar_formats::assets::AssetIndex>)->Result<(),String>{
    let paths=options.grid()?;
    if let Some(found)=paths.iter().find(|p|p.exists()){
        return Err(format!("AREA already exists: {}",found.display()));
    }
    let name=options.zone_name.trim().to_string();
    if name.is_empty()||options.zone_id.as_ref().is_some_and(|z|z.0==name){return Ok(());}
    let index=index.ok_or("A zone needs ClientData (Settings > ClientData)")?;
    let game=crate::debug_client::folder().ok_or("A zone needs a game folder (Settings)")?;
    let id=crate::zone_sky::create_map_zone(index,&game,&name)?;
    options.zone_id=Some((name,id));
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_tile_coordinates_are_encoded_as_z_then_x(){
        let mut opts=Options::default();
        assert!(opts.destination().unwrap().ends_with("ParaWorldTest.4040.area"));
        opts.tile_z=0x37;opts.tile_x=0x47;
        assert!(opts.destination().unwrap().ends_with("ParaWorldTest.3747.area"));
    }
    #[test]
    fn invalid_names_and_heights_do_not_create_files(){
        let mut opts=Options::default();
        for value in ["../bad","bad/name","bad\\name","","two words"]{
            opts.map_name=value.into();
            assert!(opts.destination().is_err());
        }
        opts.map_name="SafeName".into();
        opts.start_height=f32::NAN;
        assert!(opts.destination().is_err());
    }
    #[test]
    fn file_is_created_and_existing_file_is_never_overwritten(){
        let stamp=std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let temp=std::env::temp_dir().join(format!("paraworld-area-{}-{stamp}",std::process::id()));
        let mut opts=Options::default();
        opts.map_folder=temp.to_string_lossy().into_owned();
        opts.map_name="SafeName".into();
        let path=opts.create().unwrap().remove(0);
        assert_eq!(RawArea::from_path(&path).unwrap().cell_count(),256);
        let original=fs::read(&path).unwrap();
        assert!(opts.create().is_err());
        assert_eq!(fs::read(&path).unwrap(),original);
        let _=fs::remove_dir_all(temp);
    }
    #[test]
    fn a_grid_makes_every_tile_and_leaves_none_behind_on_a_clash(){
        let stamp=std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let temp=std::env::temp_dir().join(format!("paraworld-grid-{}-{stamp}",std::process::id()));
        let mut opts=Options::default();
        opts.map_folder=temp.to_string_lossy().into_owned();
        opts.map_name="Grid".into();
        opts.tiles_x=3;opts.tiles_z=2;
        let paths=opts.create().unwrap();
        assert_eq!(paths.len(),6);
        assert!(paths[0].ends_with("Grid.4040.area"));
        assert!(paths[5].ends_with("Grid.4142.area"));
        assert!(paths.iter().all(|p|p.is_file()));
        // A second grid overlapping the first changes nothing.
        opts.tile_x=0x42;opts.tiles_x=2;
        assert!(opts.create().is_err());
        assert_eq!(fs::read_dir(temp.join("Grid")).unwrap().count(),6);
        opts.tile_x=250;opts.tiles_x=10;
        assert!(opts.grid().is_err());
        let _=fs::remove_dir_all(temp);
    }
    /// Helper: GRID_FOLDER=<Map folder> GRID_NAME=<name> makes a 2 x 2 map for looking at it.
    #[test]
    #[ignore]
    fn make_a_small_grid(){
        let mut opts=Options::default();
        opts.map_folder=std::env::var("GRID_FOLDER").unwrap();
        opts.map_name=std::env::var("GRID_NAME").unwrap();
        opts.tiles_x=2;opts.tiles_z=2;opts.start_height=40.0;
        println!("{:?}",opts.create().unwrap());
    }
    #[test]
    fn every_cell_gets_the_zone_and_the_sky(){
        let stamp=std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let temp=std::env::temp_dir().join(format!("paraworld-zone-{}-{stamp}",std::process::id()));
        let mut opts=Options::default();
        opts.map_folder=temp.to_string_lossy().into_owned();
        opts.map_name="Zoned".into();
        opts.zone_name="Meadow".into();
        opts.zone_id=Some(("Meadow".into(),7001));
        opts.sky_id=216;
        let path=opts.create().unwrap().remove(0);
        let area=RawArea::from_path(&path).unwrap();
        let cell=area.cells[0].as_ref().unwrap();
        assert_eq!(cell.zone_id_at(8,8),Some(7001));
        assert_eq!(cell.sky_ids().unwrap()[0][3],216);
        assert_eq!(area.cells[255].as_ref().unwrap().zone_id_at(8,8),Some(7001));
        // A zone made for another name is not used.
        opts.zone_name="Other".into();
        opts.map_name="Zoned2".into();
        let plain=RawArea::from_path(&opts.create().unwrap()[0]).unwrap();
        assert_ne!(plain.cells[0].as_ref().unwrap().zone_id_at(8,8),Some(7001));
        let _=fs::remove_dir_all(temp);
    }
}
