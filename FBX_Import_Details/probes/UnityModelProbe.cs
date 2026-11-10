// Copy to Assets/Editor in a scratch Unity 6 project. Execute UnityModelProbe.Run.
using System;
using System.IO;
using System.Linq;
using System.Text;
using UnityEditor;
using UnityEngine;

public static class UnityModelProbe
{
    public static void Run()
    {
        var log = new StringBuilder();
        foreach (string path in new[] { "Assets/StaticWedge.fbx", "Assets/Hinge.fbx" })
        {
            var importer = (ModelImporter)AssetImporter.GetAtPath(path);
            importer.preserveHierarchy = false;
            importer.bakeAxisConversion = false;
            importer.SaveAndReimport();
            Dump(log, path, "initial");
            importer.preserveHierarchy = true;
            importer.SaveAndReimport();
            Dump(log, path, "preserve_only");
            importer.preserveHierarchy = false;
            importer.bakeAxisConversion = true;
            importer.SaveAndReimport();
            Dump(log, path, "bake_only");
            importer.preserveHierarchy = true;
            if (path.EndsWith("Hinge.fbx", StringComparison.Ordinal))
                importer.animationType = ModelImporterAnimationType.Generic;
            importer.SaveAndReimport();
            Dump(log, path, "explicit");
            AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate | ImportAssetOptions.ForceSynchronousImport);
            Dump(log, path, "repeat");
        }
        File.WriteAllText(Path.GetFullPath("fbx-probe.txt"), log.ToString());
    }

    private static void Dump(StringBuilder log, string path, string stage)
    {
        var importer = (ModelImporter)AssetImporter.GetAtPath(path);
        log.AppendLine($"{stage} {path} guid={AssetDatabase.AssetPathToGUID(path)}");
        log.AppendLine($"  scale={importer.globalScale:R} units={importer.useFileUnits} " +
            $"fileScale={importer.fileScale:R} bakeAxis={importer.bakeAxisConversion} preserve={importer.preserveHierarchy} " +
            $"rig={importer.animationType} resample={importer.resampleCurves} normals={importer.importNormals} " +
            $"tangents={importer.importTangents} blendShapes={importer.importBlendShapes} skin={importer.skinWeights}");
        var model = AssetDatabase.LoadAssetAtPath<GameObject>(path);
        foreach (Transform node in model.GetComponentsInChildren<Transform>(true))
            log.AppendLine($"  node {AnimationUtility.CalculateTransformPath(node, model.transform)} " +
                $"name={node.name} p={node.localPosition:F4} q={node.localRotation:F4} s={node.localScale:F4}");
        foreach (var sub in AssetDatabase.LoadAllAssetsAtPath(path).OrderBy(x => x.GetType().Name).ThenBy(x => x.name))
        {
            AssetDatabase.TryGetGUIDAndLocalFileIdentifier(sub, out string _, out long id);
            switch (sub)
            {
                case Mesh mesh:
                    log.AppendLine($"  mesh {mesh.name} id={id} vertices={mesh.vertexCount} submeshes={mesh.subMeshCount} " +
                        $"bounds={mesh.bounds.size:F4} bindposes={mesh.bindposes.Length} morphs={mesh.blendShapeCount}");
                    break;
                case Material material:
                    log.AppendLine($"  material {material.name} id={id}");
                    break;
                case AnimationClip clip:
                    var bindings = AnimationUtility.GetCurveBindings(clip);
                    log.AppendLine($"  clip {clip.name} id={id} hidden={clip.hideFlags} duration={clip.length:F4} " +
                        $"fps={clip.frameRate:F4} bindings={bindings.Length} morphBindings=" +
                        string.Join(",", bindings.Where(b => b.propertyName.StartsWith("blendShape.")).Select(b => b.propertyName)));
                    if (clip.name == "Scene" && path.EndsWith("Hinge.fbx", StringComparison.Ordinal))
                        SampleHinge(log, model, clip);
                    break;
            }
        }
    }

    private static void SampleHinge(StringBuilder log, GameObject model, AnimationClip clip)
    {
        var instance = UnityEngine.Object.Instantiate(model);
        try
        {
            var upper = instance.GetComponentsInChildren<Transform>().Single(node => node.name == "Upper");
            var renderer = instance.GetComponentInChildren<SkinnedMeshRenderer>();
            clip.SampleAnimation(instance, 0f);
            var start = upper.localRotation;
            foreach (float time in new[] { 0f, clip.length / 2f, clip.length })
            {
                clip.SampleAnimation(instance, time);
                log.AppendLine($"    sample t={time:F4} upperAngle={Quaternion.Angle(start, upper.localRotation):F3} " +
                    $"flare={renderer.GetBlendShapeWeight(0):F3}");
            }
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(instance);
        }
    }
}
