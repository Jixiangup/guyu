require 'digest'
require 'fileutils'
require 'json'
require 'yaml'

version, extension_root, output = ARGV
version_pattern = /\A(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)\z/
abort '需要 X.Y.Z 格式的版本号' unless version&.match?(version_pattern)
abort '缺少扩展目录或输出路径' unless extension_root && output

FileUtils.mkdir_p(output)
extensions = Dir.glob(File.join(extension_root, '*', 'manifest.yaml')).sort.map do |manifest|
  declaration = YAML.safe_load(File.read(manifest), aliases: false)
  name = declaration.fetch('name')
  unless name.match?(/\A[a-z0-9]+(?:-[a-z0-9]+)*\z/) && name == File.basename(File.dirname(manifest))
    abort "扩展名与安装目录不符 #{name.inspect}"
  end

  wasm = File.join(File.dirname(manifest), "#{name}.wasm")
  metadata = {}
  { 'manifest' => [manifest, "#{name}.manifest.yaml"], 'wasm' => [wasm, "#{name}.wasm"] }.each do |type, (source, asset)|
    size = File.size(source)
    abort "扩展产物为空 #{source}" unless size.positive?

    FileUtils.cp(source, File.join(output, asset))
    metadata[type] = { size: size, sha256: Digest::SHA256.file(source).hexdigest }
  end

  {
    name: name,
    label: declaration.fetch('label'),
    versions: [{ version: version, abi: declaration.fetch('abi') }.merge(metadata)]
  }
end
abort '未找到可发布的扩展' if extensions.empty?

File.write(File.join(output, 'extensions.json'), JSON.pretty_generate({ schema_version: 1, extensions: extensions }) + "\n")
